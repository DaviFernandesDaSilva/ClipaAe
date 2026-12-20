import { useEffect, useState, type CSSProperties } from 'react';
import { Keyboard } from 'lucide-react';
import type { ClipSound, Config } from '../types';
import { useT } from '../i18n';
import { usePlatform } from '../platform';
import { Modal } from './Modal';
import { SettingChoices } from './SettingChoices';
import { FPS_OPTIONS, HEIGHT_OPTIONS, PRESET_BUFFER_SECS, formatKeyCombo } from './SettingsModal';
import { ACCENT_PRESETS, applyAccentColor, normalizeAccent } from '../accent';
import { previewClipSound } from '../api';

interface OnboardingModalProps {
  config: Config;
  onFinish: (next: Config) => Promise<void>;
}

const TOTAL_STEPS = 4;

/** First-run welcome: what ClipaAe is, then the settings that matter most. */
export function OnboardingModal({ config, onFinish }: OnboardingModalProps) {
  const t = useT();
  const platform = usePlatform();
  const [step, setStep] = useState(0);
  const [draft, setDraft] = useState<Config>(config);
  const [listening, setListening] = useState(false);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);
  const [finishing, setFinishing] = useState(false);
  const [finishError, setFinishError] = useState<string | null>(null);

  useEffect(() => {
    if (!listening) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.code === 'Escape' || e.key === 'Escape') {
        setListening(false);
        setHotkeyError(null);
        return;
      }
      if (['Control', 'Alt', 'Shift', 'Meta', 'OS'].includes(e.key)) return;
      const combo = formatKeyCombo(e);
      if (combo) {
        setDraft((d) => ({ ...d, hotkey: combo }));
        setHotkeyError(null);
        setListening(false);
      } else {
        setHotkeyError(t('settings.hotkey.unsupported'));
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [listening, t]);

  const finish = async () => {
    if (finishing) return;
    setFinishing(true);
    setFinishError(null);
    try {
      await onFinish(draft);
    } catch (e) {
      // A toast would render behind this non-dismissible dialog, so
      // the failure is named here, next to the buttons that retry it.
      setFinishError(e instanceof Error ? e.message : String(e));
    } finally {
      setFinishing(false);
    }
  };
  const isLast = step === TOTAL_STEPS - 1;

  return (
    <Modal titleId="onboarding-title" busy={finishing} onClose={() => void finish()} wide dismissible={false}>
      <div className="onboarding">
        {step === 0 && (
          <div className="onboarding-welcome">
            <svg className="onboarding-mark" viewBox="0 0 40 40" aria-hidden="true">
              <rect width="40" height="40" rx="9" fill="#141414" />
              <path d="M28.5 12.5A11 11 0 1 0 28.5 27.5" fill="none" stroke="#fff" strokeWidth="5.5" />
              <path d="M17.5 15.8v8.4l7.2-4.2z" fill="var(--primary)" />
              <text x="30.5" y="36.5" fontFamily="Arial, sans-serif" fontSize="6.5" fontWeight="bold" fill="var(--primary)">Ae</text>
            </svg>
            <h2 id="onboarding-title">{t('onboarding.title')}</h2>
            <p className="onboarding-body">{t('onboarding.body')}</p>
            <p className="onboarding-credit">{t('onboarding.credit')}</p>
          </div>
        )}

        {step === 1 && (
          <div className="onboarding-step">
            <h2 id="onboarding-title">{t('onboarding.clip.title')}</h2>
            <p className="onboarding-body">{t('onboarding.clip.help')}</p>
            <div className="field-group">
              <label htmlFor="onboarding-hotkey">{t('settings.hotkey.save')}</label>
              <button
                type="button"
                id="onboarding-hotkey"
                className={`hotkey-recorder mono ${listening ? 'listening' : ''}`}
                onClick={() => {
                  setHotkeyError(null);
                  setListening(true);
                }}
              >
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                  <Keyboard size={14} />
                  {listening ? t('settings.hotkey.press') : draft.hotkey}
                </span>
                <span style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>
                  {listening ? t('settings.hotkey.listening') : t('settings.hotkey.change')}
                </span>
              </button>
              {listening && hotkeyError && (
                <div style={{ fontSize: 11, color: 'var(--danger-text)', marginTop: 4 }}>{hotkeyError}</div>
              )}
            </div>
            <SettingChoices
              id="onboarding-buffer"
              label={t('settings.replay.length')}
              value={draft.buffer_secs}
              options={[
                ...PRESET_BUFFER_SECS.map((value) => ({ value, label: `${value}s` })),
                ...(!PRESET_BUFFER_SECS.includes(draft.buffer_secs)
                  ? [{ value: draft.buffer_secs, label: t('settings.replay.custom', { value: draft.buffer_secs }) }]
                  : []),
              ]}
              onChange={(buffer_secs) => setDraft((d) => ({ ...d, buffer_secs }))}
            />
            <div className="settings-grid">
              <SettingChoices
                id="onboarding-resolution"
                label={t('settings.video.resolution')}
                value={draft.height}
                options={[
                  ...HEIGHT_OPTIONS.map((option) => (option.value === 0 ? { ...option, label: t('settings.video.native') } : option)),
                  ...(!HEIGHT_OPTIONS.some((option) => option.value === draft.height)
                    ? [{ value: draft.height, label: `${draft.height}p` }]
                    : []),
                ]}
                onChange={(height) => setDraft((d) => ({ ...d, height }))}
              />
              <SettingChoices
                id="onboarding-fps"
                label={t('settings.video.fps')}
                value={draft.fps}
                options={[
                  ...FPS_OPTIONS.map((value) => ({ value, label: `${value} FPS` })),
                  ...(!FPS_OPTIONS.includes(draft.fps) ? [{ value: draft.fps, label: `${draft.fps} FPS` }] : []),
                ]}
                onChange={(fps) => setDraft((d) => ({ ...d, fps }))}
              />
            </div>
            <p className="capture-mode-help">{t('settings.replay.memoryHelp')}</p>
          </div>
        )}

        {step === 2 && (
          <div className="onboarding-step">
            <h2 id="onboarding-title">{t('onboarding.look.title')}</h2>
            <p className="onboarding-body">{t('onboarding.look.help')}</p>
            <div className="field-group">
              <span id="onboarding-accent-label">{t('settings.accent')}</span>
              <div className="accent-options" role="group" aria-labelledby="onboarding-accent-label">
                {ACCENT_PRESETS.map((preset) => (
                  <button
                    key={preset.value}
                    type="button"
                    className={`accent-swatch ${normalizeAccent(draft.accent_color) === preset.value ? 'selected' : ''}`}
                    style={{ '--swatch': preset.value } as CSSProperties}
                    aria-label={t(preset.nameKey)}
                    aria-pressed={normalizeAccent(draft.accent_color) === preset.value}
                    onClick={() => {
                      setDraft((d) => ({ ...d, accent_color: preset.value }));
                      applyAccentColor(preset.value);
                    }}
                  />
                ))}
                <label className="accent-custom">
                  <input
                    type="color"
                    aria-label={t('settings.accent.custom')}
                    value={normalizeAccent(draft.accent_color)}
                    onChange={(e) => {
                      const accent_color = e.target.value;
                      setDraft((d) => ({ ...d, accent_color }));
                      applyAccentColor(accent_color);
                    }}
                  />
                  {t('settings.accent.custom')}
                </label>
              </div>
            </div>
            <div className="toggle-row">
              <div>
                <div style={{ fontWeight: 600 }}>{t('settings.notify')}</div>
                <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>{t('settings.notify.help2')}</div>
              </div>
              <button
                type="button"
                className={`switch-btn ${draft.notify_on_clip_saved ? 'on' : ''}`}
                onClick={() => setDraft((d) => ({ ...d, notify_on_clip_saved: !d.notify_on_clip_saved }))}
                aria-pressed={draft.notify_on_clip_saved}
                aria-label={t('settings.notify')}
              >
                <span className="switch-thumb" />
              </button>
            </div>
            <div className="field-group">
              <label htmlFor="onboarding-sound">{t('settings.clipSound')}</label>
              <div style={{ display: 'flex', gap: 8 }}>
                <select
                  id="onboarding-sound"
                  value={draft.clip_sound}
                  onChange={(e) => {
                    const sound = e.target.value as ClipSound;
                    setDraft((d) => ({ ...d, clip_sound: sound }));
                    void previewClipSound(sound).catch(() => {});
                  }}
                >
                  <option value="classic">{t('sound.classic')}</option>
                  <option value="click">{t('sound.click')}</option>
                  <option value="chime">{t('sound.chime')}</option>
                  <option value="bell">{t('sound.bell')}</option>
                  <option value="deep">{t('sound.deep')}</option>
                  <option value="none">{t('sound.none')}</option>
                </select>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => void previewClipSound(draft.clip_sound).catch(() => {})}
                >
                  {t('common.preview')}
                </button>
              </div>
            </div>
          </div>
        )}

        {step === 3 && (
          <div className="onboarding-step">
            <h2 id="onboarding-title">{t('onboarding.auto.title')}</h2>
            <p className="onboarding-body">{t('onboarding.auto.help')}</p>
            {platform.autostart && (
              <div className="toggle-row">
                <div>
                  <div style={{ fontWeight: 600 }}>
                    {platform.os === 'windows' ? t('settings.startup.windows') : t('settings.startup.login')}
                  </div>
                  <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>{t('settings.startup.help')}</div>
                </div>
                <button
                  type="button"
                  className={`switch-btn ${draft.start_with_windows ? 'on' : ''}`}
                  onClick={() => setDraft((d) => ({ ...d, start_with_windows: !d.start_with_windows }))}
                  aria-pressed={draft.start_with_windows}
                  aria-label={platform.os === 'windows' ? t('settings.startup.ariaWindows') : t('settings.startup.ariaLogin')}
                >
                  <span className="switch-thumb" />
                </button>
              </div>
            )}
            <div className="toggle-row">
              <div>
                <div style={{ fontWeight: 600 }}>{t('settings.startClipper')}</div>
                <div style={{ fontSize: 11, color: 'var(--ink-engraved)' }}>{t('settings.startClipper.help')}</div>
              </div>
              <button
                type="button"
                className={`switch-btn ${draft.start_clipper_on_launch ? 'on' : ''}`}
                onClick={() => setDraft((d) => ({ ...d, start_clipper_on_launch: !d.start_clipper_on_launch }))}
                aria-pressed={draft.start_clipper_on_launch}
                aria-label={t('settings.startClipper')}
              >
                <span className="switch-thumb" />
              </button>
            </div>
            <div className="onboarding-summary">
              <strong>{t('onboarding.summary', { hotkey: draft.hotkey, seconds: draft.buffer_secs })}</strong>
              <span>{t('onboarding.summary.hint')}</span>
            </div>
          </div>
        )}

        {finishError && <p className="update-error" role="alert">{finishError}</p>}

        <div className="onboarding-footer">
          <div className="onboarding-progress" aria-label={t('onboarding.step', { current: step + 1, total: TOTAL_STEPS })}>
            {Array.from({ length: TOTAL_STEPS }, (_, i) => (
              <span key={i} className={`onboarding-dot ${i === step ? 'active' : ''}`} />
            ))}
          </div>
          <div className="onboarding-actions">
            {step > 0 ? (
              <button type="button" className="btn-ghost" disabled={finishing} onClick={() => setStep(step - 1)}>
                {t('onboarding.back')}
              </button>
            ) : (
              <button type="button" className="btn-ghost" disabled={finishing} onClick={() => void finish()}>
                {t('onboarding.skip')}
              </button>
            )}
            {step > 0 && !isLast && (
              <button type="button" className="btn-ghost" disabled={finishing} onClick={() => void finish()}>
                {t('onboarding.skip')}
              </button>
            )}
            {isLast ? (
              <button type="button" className="btn-primary" disabled={finishing} onClick={() => void finish()}>
                {t('onboarding.finish')}
              </button>
            ) : (
              <button type="button" className="btn-primary" disabled={finishing} onClick={() => setStep(step + 1)}>
                {step === 0 ? t('onboarding.start') : t('onboarding.next')}
              </button>
            )}
          </div>
        </div>
      </div>
    </Modal>
  );
}
