import { AudioLines, BellRing, ChartColumn, ExternalLink, Gamepad2, Keyboard, Save, ShieldCheck, Sparkles, X, Zap, type LucideIcon } from 'lucide-react';
import type { ChangelogEntry } from '../changelogs';
import { openExternalUrl } from '../api';
import { useLanguage, useT } from '../i18n';
import { Modal } from './Modal';

const ICONS: Record<string, LucideIcon> = {
  BellRing,
  Zap,
  Gamepad2,
  AudioLines,
  Keyboard,
  Sparkles,
  Save,
  ShieldCheck,
  ChartColumn,
};

interface WhatsNewModalProps {
  version: string;
  entry: ChangelogEntry;
  onClose: () => void;
}

/** Shown once after an update; closing it records the version as seen. */
export function WhatsNewModal({ version, entry, onClose }: WhatsNewModalProps) {
  const t = useT();
  const { language } = useLanguage();
  const releaseUrl = `https://github.com/DaviFernandesDaSilva/ClipaAe/releases/tag/v${version}`;

  return (
    <Modal titleId="whatsnew-title" busy={false} onClose={onClose}>
      <div className="whatsnew">
        <div className="modal-header">
          <div className="modal-title-group whatsnew-title-group">
            <span className="whatsnew-version-badge">v{version}</span>
            <div>
              <h2 id="whatsnew-title">{t('whatsnew.title', { version })}</h2>
              <p className="modal-subtitle">{t('whatsnew.subtitle')}</p>
            </div>
          </div>
          <button type="button" className="btn-icon" aria-label={t('common.close')} onClick={onClose}>
            <X size={16} />
          </button>
        </div>
        <div className="modal-body whatsnew-body">
          <ul className="whatsnew-list">
            {entry.items.map((item, index) => {
              const Icon = (item.icon && ICONS[item.icon]) || Sparkles;
              return (
                <li key={index}>
                  <span className="whatsnew-icon" aria-hidden="true">
                    <Icon size={17} />
                  </span>
                  <p>{language === 'pt-BR' ? item.pt : item.en}</p>
                </li>
              );
            })}
          </ul>
        </div>
        <div className="modal-footer whatsnew-footer">
          <button type="button" className="btn-ghost whatsnew-release-link"
            onClick={() => void openExternalUrl(releaseUrl)}>
            <ExternalLink size={13} /> {t('whatsnew.releaseLink')}
          </button>
          <button type="button" className="btn-primary" onClick={onClose} autoFocus>
            {t('whatsnew.gotIt')}
          </button>
        </div>
      </div>
    </Modal>
  );
}
