//! Continuous Media Foundation encoding of GPU video and PCM audio into a bounded RAM replay.
use crate::packet_sink::PacketSink;
use encore_encode::{RingBuffer, Snapshot};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::core::Interface;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use windows::Win32::Media::MediaFoundation::{
    eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_Main,
    CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonMaxBitRate, CODECAPI_AVEncCommonMeanBitRate,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncVideoMaxKeyframeDistance,
    ICodecAPI, IMF2DBuffer, IMFDXGIDeviceManager, IMFSinkWriter, MFAudioFormat_AAC, MFAudioFormat_PCM,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFCreateSinkWriterFromMediaSink, MFMediaType_Audio, MFMediaType_Video, MFShutdown, MFStartup,
    MFNominalRange_0_255, MFNominalRange_16_235, MFVideoFormat_ARGB32, MFVideoFormat_H264,
    MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_sRGB,
    MFVideoTransferMatrix_BT709, MFSTARTUP_NOSOCKET, MF_LOW_LATENCY,
    MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MAX_KEYFRAME_SPACING, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_D3D_MANAGER, MF_SINK_WRITER_ENCODER_CONFIG,
    MF_VERSION,
};
use windows::Win32::System::Variant::{VARIANT, VT_UI4};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::{
    core::{HSTRING, PCWSTR},
    Win32::Media::MediaFoundation::MFCreateSinkWriterFromURL,
};

pub type Err = Box<dyn std::error::Error + Send + Sync>;

fn variant_ui4(value: u32) -> VARIANT {
    let mut variant = VARIANT::default();
    unsafe {
        (*variant.Anonymous.Anonymous).vt = VT_UI4;
        (*variant.Anonymous.Anonymous).Anonymous.ulVal = value;
    }
    variant
}

/// Bound the hardware encoder's rate control to the requested bitrate.
///
/// `MF_MT_AVG_BITRATE` alone is not enough on every vendor: AMD's AMF
/// encoder treats it as a VBR target with a default peak of 2x and
/// rides near that peak in high-motion scenes, doubling clip sizes
/// (30 Mbps target -> 60 Mbps clips; 20 Mbps target -> 40 Mbps).
/// Peak-constrained VBR did not stick on AMF either, so use CBR,
/// which every vendor's encoder honors: the mean bitrate becomes the
/// actual average and clip sizes stay predictable. Best effort:
/// encoders that reject a property simply keep their defaults, and
/// the readbacks are logged so diagnostics show what stuck. Logging
/// goes to stderr: stdout to a file is block-buffered in Rust and
/// would sit unflushed while the recorder stays alive.
///
/// AMF's MF encoder does not expose the encoder-config service at
/// all (`MF_E_UNSUPPORTED_SERVICE`, seen in diagnostics), so on AMD
/// adapters this returns early and `encoder_avg_bitrate`'s
/// compensation is what bounds the output instead.
fn bound_encoder_rate_control(writer: &IMFSinkWriter, video_stream: u32, bitrate: u32, fps: u32) {
    unsafe {
        let mut codec_ptr: *mut core::ffi::c_void = core::ptr::null_mut();
        let service = writer.GetServiceForStream(
            video_stream,
            &MF_SINK_WRITER_ENCODER_CONFIG,
            &ICodecAPI::IID,
            &mut codec_ptr,
        );
        if service.is_err() || codec_ptr.is_null() {
            eprintln!("encoder rate control: encoder config unavailable ({service:?}); keeping defaults");
            return;
        }
        let codec = ICodecAPI::from_raw(codec_ptr);
        let mode = variant_ui4(eAVEncCommonRateControlMode_CBR.0 as u32);
        let mode_result = codec.SetValue(&CODECAPI_AVEncCommonRateControlMode, &mode);
        let mean = variant_ui4(bitrate);
        let mean_result = codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &mean);
        let peak = variant_ui4(bitrate);
        let peak_result = codec.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &peak);
        // One second of VBV buffer: strict CBR without starving
        // brief complexity spikes.
        let buffer = variant_ui4(bitrate);
        let buffer_result = codec.SetValue(&CODECAPI_AVEncCommonBufferSize, &buffer);
        // Second route to a 1 s keyframe spacing, next to
        // MF_MT_MAX_KEYFRAME_SPACING on the output type: some
        // encoders honour only one of them. The property is the
        // maximum number of frames between key frames (VT_UI4).
        // Best effort like the rest: AMD and NVIDIA MF encoders do
        // not expose this service at all and return above, and the
        // save path now trims the excess when spacing stays rare.
        let keyframe_distance = variant_ui4(fps.max(1));
        let keyframe_result =
            codec.SetValue(&CODECAPI_AVEncVideoMaxKeyframeDistance, &keyframe_distance);
        let readback = |api: &windows_core::GUID| match codec.GetValue(api) {
            Ok(value) => (*value.Anonymous.Anonymous).Anonymous.ulVal,
            Err(_) => u32::MAX,
        };
        eprintln!(
            "encoder rate control: target {bitrate} bps; set mode={mode_result:?} mean={mean_result:?} max={peak_result:?} buffer={buffer_result:?} keyframe_distance={keyframe_result:?}; readback mode={} mean={} max={} buffer={} keyframe_distance={}",
            readback(&CODECAPI_AVEncCommonRateControlMode),
            readback(&CODECAPI_AVEncCommonMeanBitRate),
            readback(&CODECAPI_AVEncCommonMaxBitRate),
            readback(&CODECAPI_AVEncCommonBufferSize),
            readback(&CODECAPI_AVEncVideoMaxKeyframeDistance),
        );
    }
}

/// The `MF_MT_AVG_BITRATE` to put on the output type for a target
/// bitrate. AMD's AMF encoder treats it as a VBR mean with a default
/// peak of 2x and rides that peak in gameplay (measured: 30 Mbps ->
/// 60.1 Mbps clips, 20 Mbps -> 40.7 Mbps), and it does not expose
/// the CodecAPI service that would bound it, so halve the mean on
/// AMD adapters: the 2x peak lands on the target and gameplay
/// averages at the target, while calmer scenes simply produce
/// smaller files. Other vendors honor the mean as the average (and
/// accept the CBR properties above), so they get the target as-is.
pub fn adapter_vendor_id(device: &ID3D11Device) -> u32 {
    unsafe {
        device
            .cast::<IDXGIDevice>()
            .and_then(|dxgi| dxgi.GetAdapter())
            .and_then(|adapter| adapter.GetDesc())
            .map(|desc| desc.VendorId)
            .unwrap_or(0)
    }
}

pub fn encoder_display_name_for(device: &ID3D11Device) -> &'static str {
    encore_encode::encoder_display_name(adapter_vendor_id(device))
}

fn encoder_avg_bitrate(device: &ID3D11Device, bitrate: u32) -> u32 {
    let vendor_id = adapter_vendor_id(device);
    if vendor_id == 0x1002 {
        // AMF rides above its nominal 2x peak in busy scenes (measured
        // 35-41 Mbps average at a 30 Mbps target with AVG 15 Mbps), so
        // divide by 2.3 instead of 2 to land the average on target.
        let avg = (bitrate as f64 / 2.3).round() as u32;
        eprintln!(
            "encoder rate control: AMD adapter (vendor {vendor_id:#x}); MF_MT_AVG_BITRATE {avg} for target {bitrate} (AMF VBR peak compensation)"
        );
        avg
    } else if vendor_id == 0x10de {
        // NVENC's MF encoder also lacks the CodecAPI service
        // (MF_E_UNSUPPORTED_SERVICE), so it runs VBR around the mean
        // and overshoots in busy scenes (measured 37.8 Mbps average
        // at a 30 Mbps target, ~1.26x). Divide by 1.3 to land the
        // average on target.
        let avg = (bitrate as f64 / 1.3).round() as u32;
        eprintln!(
            "encoder rate control: NVIDIA adapter (vendor {vendor_id:#x}); MF_MT_AVG_BITRATE {avg} for target {bitrate} (NVENC VBR overshoot compensation)"
        );
        avg
    } else {
        eprintln!("encoder rate control: adapter vendor {vendor_id:#x}; MF_MT_AVG_BITRATE {bitrate}");
        bitrate
    }
}

/// Ensure COM MTA is initialized on the calling worker thread.
pub fn ensure_com_mta() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

#[inline]
fn pack_u32(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

/// Total 48 kHz audio samples elapsed at the start of frame `frame_idx`.
#[inline]
pub fn audio_samples_at_frame(frame_idx: u64, fps: u32) -> u64 {
    ((frame_idx as u128 * 48_000) / fps.max(1) as u128) as u64
}

/// Convert a count in `rate` units per second into 100-ns ticks.
#[inline]
pub fn ticks_100ns(count: u64, rate: u32) -> i64 {
    ((count as i128 * 10_000_000) / rate.max(1) as i128) as i64
}

/// Shared D3D11 + Media Foundation DXGI device manager + WinRT D3D11 device.
pub struct MfGpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub winrt_device: IDirect3DDevice,
    pub dev_mgr: IMFDXGIDeviceManager,
}

unsafe impl Send for MfGpu {}
unsafe impl Sync for MfGpu {}

impl MfGpu {
    pub fn new() -> Result<Self, Err> {
        Self::on_adapter(None)
    }

    pub(crate) fn on_adapter(adapter: Option<&IDXGIAdapter>) -> Result<Self, Err> {
        ensure_com_mta();
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)?;
            let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let mut dev = None;
            let mut ctx = None;
            let mut level = D3D_FEATURE_LEVEL::default();
            D3D11CreateDevice(
                adapter,
                if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE },
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                Some(&mut level),
                Some(&mut ctx),
            )?;
            let device = dev.ok_or("D3D11CreateDevice returned no device")?;
            let context = ctx.ok_or("D3D11CreateDevice returned no context")?;
            let mt: ID3D11Multithread = device.cast()?;
            let _ = mt.SetMultithreadProtected(true);

            let dxgi_dev: IDXGIDevice = device.cast()?;
            let winrt_device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi_dev)?.cast()?;

            let mut reset_token = 0u32;
            let mut dev_mgr = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut dev_mgr)?;
            let dev_mgr = dev_mgr.ok_or("MFCreateDXGIDeviceManager returned None")?;
            dev_mgr.ResetDevice(&device, reset_token)?;

            Ok(Self { device, context, winrt_device, dev_mgr })
        }
    }
}

impl Drop for MfGpu {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

/// Shared input setup for the live packet sink and file-based codec tests.
pub struct SampleWriter {
    writer: IMFSinkWriter,
    video_stream: u32,
    audio_streams: Vec<u32>,
}

// Safe across worker threads when every participating thread initializes COM MTA via `ensure_com_mta()`.
unsafe impl Send for SampleWriter {}

impl SampleWriter {
    pub fn open(
        gpu: &MfGpu,
        path: &Path,
        in_size: (u32, u32),
        out_size: (u32, u32),
        fps: u32,
        bitrate: u32,
        audio_tracks: usize,
    ) -> Result<Self, Err> {
        ensure_com_mta();
        let fps = fps.max(1);
        let out_h = HSTRING::from(path.as_os_str());
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let attrs = attrs.unwrap();
            attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &gpu.dev_mgr)?;
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;

            let writer: IMFSinkWriter = MFCreateSinkWriterFromURL(PCWSTR(out_h.as_ptr()), None, &attrs)?;

            Self::configure(writer, in_size, out_size, fps, bitrate, encoder_avg_bitrate(&gpu.device, bitrate), audio_tracks)
        }
    }

    fn configure(
        writer: IMFSinkWriter,
        in_size: (u32, u32),
        out_size: (u32, u32),
        fps: u32,
        bitrate: u32,
        avg_bitrate: u32,
        audio_tracks: usize,
    ) -> Result<Self, Err> {
        unsafe {
            let v_out = MFCreateMediaType()?;
            v_out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            v_out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            v_out.SetUINT32(&MF_MT_AVG_BITRATE, avg_bitrate)?;
            v_out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            v_out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
            v_out.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, fps)?;
            v_out.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32(out_size.0, out_size.1))?;
            v_out.SetUINT64(&MF_MT_FRAME_RATE, pack_u32(fps, 1))?;
            v_out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u32(1, 1))?;
            // Tag the H.264 output as BT.709 limited range so players
            // reproduce the captured colours instead of guessing a matrix.
            v_out.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            v_out.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            v_out.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            v_out.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_sRGB.0 as u32)?;
            let video_stream = writer.AddStream(&v_out)?;

            let v_in = MFCreateMediaType()?;
            v_in.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            v_in.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_ARGB32)?;
            v_in.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            v_in.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32(in_size.0, in_size.1))?;
            v_in.SetUINT64(&MF_MT_FRAME_RATE, pack_u32(fps, 1))?;
            v_in.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u32(1, 1))?;
            // Captured desktop frames are full-range sRGB. Without these
            // attributes the encoder converts with default assumptions
            // (BT.601 / limited range), shifting contrast and saturation.
            v_in.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_0_255.0 as u32)?;
            v_in.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            v_in.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            v_in.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_sRGB.0 as u32)?;
            writer.SetInputMediaType(video_stream, &v_in, None)?;
            bound_encoder_rate_control(&writer, video_stream, bitrate, fps);

            let mut audio_streams = Vec::with_capacity(audio_tracks);
            for _ in 0..audio_tracks {
                let a_out = MFCreateMediaType()?;
                a_out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                a_out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
                a_out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                a_out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
                a_out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                a_out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)?;
                let a_stream = writer.AddStream(&a_out)?;

                let a_in = MFCreateMediaType()?;
                a_in.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                a_in.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
                a_in.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                a_in.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
                a_in.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                a_in.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000)?;
                a_in.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
                writer.SetInputMediaType(a_stream, &a_in, None)?;
                audio_streams.push(a_stream);
            }

            writer.BeginWriting()?;
            Ok(Self { writer, video_stream, audio_streams })
        }
    }

    /// Write one sample, retrying briefly on MF_E_SAMPLEALLOCATOR_EMPTY
    /// (0xC00D4A3E): the sink writer returns it when the encoder has
    /// not consumed the previous sample yet, and dropping the frame
    /// (the old behavior) lost video/audio and flooded the log.
    unsafe fn write_sample_retry(
        &self,
        stream: u32,
        sample: &windows::Win32::Media::MediaFoundation::IMFSample,
    ) -> Result<(), Err> {
        unsafe {
            let mut attempt = 0;
            loop {
                match self.writer.WriteSample(stream, sample) {
                    Ok(()) => return Ok(()),
                    Err(e) if e.code().0 == 0xC00D4A3Eu32 as i32 && attempt < 25 => {
                        attempt += 1;
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }

    pub fn write_video(&self, tex: &ID3D11Texture2D, pts_100ns: i64, dur_100ns: i64) -> Result<(), Err> {
        unsafe {
            let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)?;
            let buf2d: IMF2DBuffer = buf.cast()?;
            let len = buf2d.GetContiguousLength()?;
            buf.SetCurrentLength(len)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime(pts_100ns)?;
            sample.SetSampleDuration(dur_100ns)?;
            self.write_sample_retry(self.video_stream, &sample)?;
            Ok(())
        }
    }

    pub fn write_audio(&self, track: usize, pcm: &[u8], pts_100ns: i64, dur_100ns: i64) -> Result<(), Err> {
        if pcm.is_empty() {
            return Ok(());
        }
        unsafe {
            let buf = MFCreateMemoryBuffer(pcm.len() as u32)?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr(), ptr, pcm.len());
            buf.Unlock()?;
            buf.SetCurrentLength(pcm.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime(pts_100ns)?;
            sample.SetSampleDuration(dur_100ns)?;
            self.write_sample_retry(self.audio_streams[track], &sample)?;
            Ok(())
        }
    }

    pub fn finalize(self) -> Result<(), Err> {
        ensure_com_mta();
        unsafe {
            self.writer.Finalize()?;
        }
        Ok(())
    }
}

/// One encoder for an entire capture size/quality epoch. Saving never finalizes it.
pub struct ReplayEncoder {
    encoder: SampleWriter, // Drop the writer before shutting down its custom sink.
    sink: PacketSink,
    replay: Arc<Mutex<RingBuffer>>,
}

pub struct ReplaySnapshot {
    pub packets: Snapshot,
    pub formats: Vec<windows::Win32::Media::MediaFoundation::IMFMediaType>,
}

// Snapshot types are independent MF attribute copies; the save worker initializes COM MTA.
unsafe impl Send for ReplaySnapshot {}

impl ReplayEncoder {
    pub fn open(
        gpu: &MfGpu,
        replay: Arc<Mutex<RingBuffer>>,
        in_size: (u32, u32),
        out_size: (u32, u32),
        fps: u32,
        bitrate: u32,
        perf: Arc<crate::perf::PerfShared>,
    ) -> Result<Self, Err> {
        ensure_com_mta();
        let sink = PacketSink::new(replay.clone(), perf);
        let encoder = unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let attrs = attrs.unwrap();
            attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &gpu.dev_mgr)?;
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
            let writer = MFCreateSinkWriterFromMediaSink(&sink.interface, &attrs)?;
            SampleWriter::configure(writer, in_size, out_size, fps.max(1), bitrate, encoder_avg_bitrate(&gpu.device, bitrate), 3)?
        };
        Ok(Self { encoder, sink, replay })
    }

    pub fn samples(&self) -> &SampleWriter {
        &self.encoder
    }
    pub fn snapshot(&self, duration: Duration) -> Result<ReplaySnapshot, Err> {
        let formats = self.sink.formats()?;
        let packets = self
            .replay
            .lock()
            .unwrap()
            .snapshot(duration)
            .ok_or("Replay is warming up or waiting for a keyframe after memory pressure")?;
        Ok(ReplaySnapshot { packets, formats })
    }
    pub fn finish(&self) -> Result<(), Err> {
        unsafe {
            self.encoder.writer.Finalize()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuous_encoder_emits_h264_and_three_aac_tracks_to_ram() {
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let gpu = MfGpu::new().unwrap();
        let replay = Arc::new(Mutex::new(RingBuffer::new(Duration::from_secs(2), 32 * 1024 * 1024)));
        let encoder = ReplayEncoder::open(&gpu, replay.clone(), (640, 360), (640, 360), 60, 2_000_000, Arc::new(crate::perf::PerfShared::new())).unwrap();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 640,
            Height: 360,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let mut texture = None;
        unsafe {
            gpu.device.CreateTexture2D(&desc, None, Some(&mut texture)).unwrap();
        }
        let texture = texture.unwrap();
        for frame in 0..120 {
            let pts = ticks_100ns(frame, 60);
            let duration = ticks_100ns(frame + 1, 60) - pts;
            encoder.samples().write_video(&texture, pts, duration).unwrap();
            let pcm = vec![0; 800 * 4];
            for track in 0..3 {
                encoder.samples().write_audio(track, &pcm, pts, duration).unwrap();
            }
        }
        encoder.finish().unwrap();
        let snapshot = encoder.snapshot(Duration::from_secs(1)).unwrap();
        assert_eq!(snapshot.formats.len(), 4);
        assert!(snapshot.packets.streams[0].len() >= 55);
        assert!(snapshot.packets.streams[0][0].info.keyframe);
        for stream in snapshot.packets.streams.iter().skip(1) {
            assert!(stream.len() >= 40);
        }
        let output = std::env::temp_dir().join(format!("encore_ram_mux_{}.mp4", std::process::id()));
        let _ = std::fs::remove_file(&output);
        let routing = encore_common::diagnostics::plan_audio_sources(
            &encore_common::diagnostics::AudioPlanInputs::from_config(
                &encore_common::Config::default(),
                encore_common::diagnostics::RoutingTargetKind::Window,
                None,
                encore_common::diagnostics::SessionKind::Replay,
                false,
            ),
        );
        crate::clip::save_replay(snapshot, &output, Some("RAM test"), &routing).unwrap();
        let result = std::process::Command::new(crate::clip::ffmpeg_path())
            .arg("-i")
            .arg(&output)
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let description = String::from_utf8_lossy(&result.stderr);
        assert_eq!(description.lines().filter(|s| s.contains("Audio: aac")).count(), 3);
        assert!(description.contains("encore_game:RAM test"));
        std::fs::remove_file(output).unwrap();
        assert!(replay.lock().unwrap().live_bytes() <= 32 * 1024 * 1024);
    }

    #[test]
    fn rational_frame_clock_and_audio_clock_stay_aligned() {
        for fps in [30u32, 60, 120, 144, 240] {
            let frames = fps as u64 * 120;
            let samples = audio_samples_at_frame(frames, fps);
            assert_eq!(samples, 120 * 48_000);
            assert_eq!(ticks_100ns(frames, fps), ticks_100ns(samples, 48_000));
        }
    }
}
