import { usePlatform } from '../platform';
import { X } from 'lucide-react';
import { version } from '../../package.json';
import type { Updater } from '../updater';
import { Modal } from './Modal';
import { useT } from '../i18n';

export function UpdateSettings({ updater }: { updater: Updater }) {
  const platform = usePlatform();
  const t = useT();
  if (!platform.updates) return <section className="settings-section">
    <h3>{t('updates.title')}</h3>
    <p className="capture-mode-help">{t('updates.previewHelp', { version })}</p>
  </section>;
  return (
    <section className="settings-section update-settings" aria-labelledby="updates-heading">
      <div className="update-row">
        <div>
          <h3 id="updates-heading">{t('updates.title')}</h3>
          <p className="capture-mode-help">{t('updates.checksHelp', { version })}</p>
        </div>
        <button type="button" className="btn-secondary" disabled={updater.phase === 'checking' || updater.busy}
          onClick={() => void updater.check()}>
          {updater.phase === 'checking' ? t('updates.checking') : t('updates.check')}
        </button>
      </div>
      <div aria-live="polite">
        {updater.phase === 'upToDate' && <p className="capture-mode-help">{t('updates.upToDate')}</p>}
        {updater.error && <p className="update-error" role="alert">{updater.error}</p>}
        {updater.phase === 'opened' && <p className="capture-mode-help">{t('updates.openedDownload')}</p>}
        {updater.update && <button type="button" className="btn-ghost" onClick={updater.review}>
          {t('updates.reviewVersion', { version: updater.update.version })}
        </button>}
      </div>
    </section>
  );
}

export function UpdateNotice({ updater }: { updater: Updater }) {
  const t = useT();
  if (!updater.update) return null;
  if (!updater.showNotice) {
    // Dismissed the modal: keep a loud reminder pinned to the bottom
    // corner so the update never fully disappears from view.
    return (
      <aside className="update-toast" aria-label={t('updates.availableAria')}>
        <div className="update-toast-text">
          <strong>{t('updates.available', { version: updater.update.version })}</strong>
          <span>{t('updates.readyWhenYouAre')}</span>
        </div>
        <button type="button" className="btn-primary" onClick={() => void updater.install()} disabled={updater.busy}>
          {updater.busy ? t('updates.updating') : t('updates.updateAndRestart')}
        </button>
      </aside>
    );
  }
  // The old thin banner was too easy to miss, so the launch notice is
  // now a modal: version up front, the top release notes, one clear
  // update button. "Later" dismisses it for this session only; the
  // next launch asks again.
  const notes = (updater.update.notes ?? '')
    .split(/\n\s*\n/)
    .map((block) => block.replace(/^#+\s*/gm, '').replace(/^[-*]\s*/gm, '').replace(/\s+/g, ' ').trim())
    .filter((line) => line.length > 0)
    .slice(0, 4);
  return (
    <Modal titleId="update-notice-title" busy={updater.busy} onClose={updater.dismiss}>
      <div className="modal-header">
        <div>
          <h2 id="update-notice-title">{t('updates.dialogTitle', { version: updater.update.version })}</h2>
          <p className="modal-subtitle">{t('updates.readyWhenYouAre')}</p>
        </div>
        <button type="button" className="btn-icon" aria-label={t('updates.closeUpdate')} disabled={updater.busy} onClick={updater.dismiss}>
          <X size={15} />
        </button>
      </div>
      <div className="modal-body update-body">
        {notes.length > 0 && (
          <ul className="update-notes">
            {notes.map((line, i) => <li key={i}>{line}</li>)}
          </ul>
        )}
        <p>{t('updates.willRestart')}</p>
        <div aria-live="polite">
          {updater.phase === 'downloading' && <p>{updater.progress.total
            ? t('updates.downloadingPercent', { percent: Math.min(100, Math.round((updater.progress.downloaded / updater.progress.total) * 100)) })
            : t('updates.downloading')}</p>}
          {updater.phase === 'preparing' && <p>{t('updates.finishing')}</p>}
          {updater.phase === 'installing' && <p>{t('updates.installing')}</p>}
          {updater.phase === 'opened' && <p>{t('updates.openedDownload')}</p>}
          {updater.error && <p className="update-error" role="alert">{updater.error}</p>}
        </div>
      </div>
      <div className="modal-footer">
        <button type="button" className="btn-ghost" onClick={updater.dismiss} disabled={updater.busy}>{t('updates.later')}</button>
        {updater.phase === 'error' ? <button type="button" className="btn-primary" onClick={() => void updater.check()}>{t('updates.checkAgain')}</button>
          : updater.phase === 'opened' ? <button type="button" className="btn-primary" onClick={updater.dismiss}>{t('updates.closeUpdate')}</button>
          : <button type="button" className="btn-primary" disabled={updater.busy || updater.phase === 'checking'} onClick={() => void updater.install()}>
            {updater.busy ? t('updates.updating') : t('updates.updateAndRestart')}
          </button>}
      </div>
    </Modal>
  );
}

export function UpdateDialog({ updater }: { updater: Updater }) {
  const t = useT();
  if (!updater.dialogOpen || !updater.update) return null;
  return (
    <Modal titleId="update-title" busy={updater.busy} onClose={updater.close}>
      <div className="modal-header">
        <div>
          <h2 id="update-title">{t('updates.dialogTitle', { version: updater.update.version })}</h2>
          <p className="modal-subtitle">{t('updates.readyWhenYouAre')}</p>
        </div>
        <button type="button" className="btn-icon" aria-label={t('updates.closeUpdate')} disabled={updater.busy} onClick={updater.close}>
          <X size={15} />
        </button>
      </div>
      <div className="modal-body update-body">
        <p>{t('updates.willRestart')}</p>
        <div aria-live="polite">
          {updater.phase === 'downloading' && <p>{updater.progress.total
            ? t('updates.downloadingPercent', { percent: Math.min(100, Math.round((updater.progress.downloaded / updater.progress.total) * 100)) })
            : t('updates.downloading')}</p>}
          {updater.phase === 'preparing' && <p>{t('updates.finishing')}</p>}
          {updater.phase === 'installing' && <p>{t('updates.installing')}</p>}
          {updater.phase === 'opened' && <p>{t('updates.openedDownload')}</p>}
          {updater.error && <p className="update-error" role="alert">{updater.error}</p>}
        </div>
      </div>
      <div className="modal-footer">
        <button type="button" className="btn-ghost" onClick={updater.close} disabled={updater.busy}>{t('updates.later')}</button>
        {updater.phase === 'error' ? <button type="button" className="btn-primary" onClick={() => void updater.check()}>{t('updates.checkAgain')}</button>
          : updater.phase === 'opened' ? <button type="button" className="btn-primary" onClick={updater.close}>{t('updates.closeUpdate')}</button>
          : <button type="button" className="btn-primary" disabled={updater.busy || updater.phase === 'checking'} onClick={() => void updater.install()}>
            {updater.busy ? t('updates.updating') : t('updates.updateAndRestart')}
          </button>}
      </div>
    </Modal>
  );
}
