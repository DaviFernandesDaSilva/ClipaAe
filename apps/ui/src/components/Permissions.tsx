import { useCallback, useEffect, useRef, useState } from 'react';
import { Check, RotateCcw, X } from 'lucide-react';
import {
  getMacosPermissions,
  requestMacosPermission,
  resetMacosPermissions,
  restartRecorder,
  startRecorder,
} from '../api';
import type { MacosPermissions, PermissionKind, PermissionState } from '../types';
import { useT, type TranslationKey } from '../i18n';

// macOS files Screen Recording and Microphone under the outer ClipaAe app that
// contains the recorder, but Input Monitoring under the recorder bundle itself.
// Naming the right entry matters: switching on the other one changes nothing.
const ITEMS: { kind: PermissionKind; labelKey: TranslationKey; detailKey: TranslationKey; listedAs: string }[] = [
  { kind: 'screen', labelKey: 'permissions.screenLabel', detailKey: 'permissions.screenDetail', listedAs: 'ClipaAe' },
  { kind: 'microphone', labelKey: 'permissions.micLabel', detailKey: 'permissions.micDetail', listedAs: 'ClipaAe' },
  { kind: 'input_monitoring', labelKey: 'permissions.inputLabel', detailKey: 'permissions.inputDetail', listedAs: 'ClipaAe Recorder' },
];

const STATE_LABEL: Record<PermissionState, TranslationKey> = {
  granted: 'permissions.stateAllowed',
  denied: 'permissions.stateNotAllowed',
  restricted: 'permissions.stateBlocked',
  not_determined: 'permissions.stateNotAllowed',
};

const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * macOS only: every capture permission belongs to the ClipaAe Recorder bundle, so
 * this panel reads and requests them through the running recorder.
 */
export function PermissionSettings() {
  const t = useT();
  const [permissions, setPermissions] = useState<MacosPermissions | null>(null);
  const [working, setWorking] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirmReset, setConfirmReset] = useState(false);
  const mounted = useRef(true);

  const refresh = useCallback(() => {
    getMacosPermissions()
      .then((value) => { if (mounted.current) setPermissions(value); })
      .catch((reason) => { if (mounted.current) setError(errorText(reason)); });
  }, []);

  useEffect(() => {
    mounted.current = true;
    refresh();
    // Microphone and Input Monitoring changes are visible immediately; poll so the
    // panel follows toggles made in System Settings without a manual refresh.
    const timer = window.setInterval(refresh, 2000);
    window.addEventListener('focus', refresh);
    return () => {
      mounted.current = false;
      window.clearInterval(timer);
      window.removeEventListener('focus', refresh);
    };
  }, [refresh]);

  const run = async (label: string, action: () => Promise<MacosPermissions | void>) => {
    setWorking(label);
    setError(null);
    try {
      const value = await action();
      if (value && mounted.current) setPermissions(value);
      else refresh();
    } catch (reason) {
      if (mounted.current) setError(errorText(reason));
    } finally {
      if (mounted.current) setWorking(null);
    }
  };

  // The recorder asks macOS first (that adds ClipaAe Recorder to the list), then
  // opens the matching System Settings pane wherever the switch has to be turned on.
  const allow = (kind: PermissionKind) => run(kind, () => {
    return requestMacosPermission(kind);
  });

  if (!permissions) {
    return (
      <section className="settings-section" aria-labelledby="permissions-heading">
        <h3 id="permissions-heading">{t('settings.section.permissions')}</h3>
        <p className="capture-mode-help">{error ?? t('permissions.checking')}</p>
      </section>
    );
  }

  return (
    <section className="settings-section permission-settings" aria-labelledby="permissions-heading">
      <div>
        <h3 id="permissions-heading">{t('settings.section.permissions')}</h3>
        <p className="capture-mode-help">
          {t('permissions.help')}
        </p>
      </div>

      {!permissions.running ? (
        <div className="permission-row">
          <div className="permission-text">
            <span className="permission-label">{t('permissions.recorderNotRunning')}</span>
            <span className="capture-mode-help">{t('permissions.startToCheck')}</span>
          </div>
          <button type="button" className="btn-secondary" disabled={!!working}
            onClick={() => void run('start', startRecorder)}>
            {working === 'start' ? t('permissions.starting') : t('permissions.startRecorder')}
          </button>
        </div>
      ) : (
        <ul className="permission-list">
          {ITEMS.map(({ kind, labelKey, detailKey, listedAs }) => {
            const state = permissions[kind] ?? 'not_determined';
            const granted = state === 'granted';
            const Icon = granted ? Check : X;
            return (
              <li className="permission-row" key={kind}>
                <span className={`permission-state ${granted ? 'granted' : 'missing'}`} aria-hidden="true">
                  <Icon size={14} strokeWidth={3} />
                </span>
                <div className="permission-text">
                  <span className="permission-label">{t(labelKey)}</span>
                  <span className="capture-mode-help">{t(detailKey)}</span>
                  {!granted && <span className="capture-mode-help">{t('permissions.switchOnBefore')} <strong>{listedAs}</strong> {t('permissions.switchOnAfter')}</span>}
                </div>
                <span className={`permission-badge ${granted ? 'granted' : 'missing'}`}>{t(STATE_LABEL[state])}</span>
                {!granted && (
                  <button type="button" className="btn-primary permission-allow" disabled={!!working || state === 'restricted'}
                    aria-label={t('permissions.allowNamed', { label: t(labelKey) })} onClick={() => void allow(kind)}>
                    {working === kind ? t('permissions.opening') : t('permissions.allow')}
                  </button>
                )}
              </li>
            );
          })}
        </ul>
      )}

      {permissions.running && permissions.screen !== 'granted' && (
        <div className="permission-notice" role="status">
          <span>{t('permissions.screenRestartNotice')}</span>
          <button type="button" className="btn-secondary" disabled={!!working}
            onClick={() => void run('restart', restartRecorder)}>
            {working === 'restart' ? t('permissions.restarting') : t('permissions.restartRecorder')}
          </button>
        </div>
      )}

      {permissions.running && permissions.independent === false && (
        <div className="permission-notice" role="status">
          <span>{t('permissions.olderRecorderNotice')}</span>
          <button type="button" className="btn-secondary" disabled={!!working}
            onClick={() => void run('restart', restartRecorder)}>
            {working === 'restart' ? t('permissions.restarting') : t('permissions.restartRecorder')}
          </button>
        </div>
      )}

      {permissions.adhoc_signature && (
        <p className="capture-mode-help permission-warning" role="note">
          {t('permissions.adhocBefore')} <code>npm --prefix apps/ui run setup:macos-signing</code> {t('permissions.adhocAfter')}
        </p>
      )}

      <div className="permission-reset">
        <span className="capture-mode-help">
          {t('permissions.resetHelp')}
        </span>
        {confirmReset ? (
          <span className="permission-reset-actions">
            <button type="button" className="btn-ghost" disabled={!!working} onClick={() => setConfirmReset(false)}>{t('common.cancel')}</button>
            <button type="button" className="btn-secondary" disabled={!!working}
              onClick={() => void run('reset', resetMacosPermissions).then(() => {
                setConfirmReset(false);
              })}>
              {working === 'reset' ? t('permissions.resetting') : t('permissions.resetNow')}
            </button>
          </span>
        ) : (
          <button type="button" className="btn-ghost" disabled={!!working} onClick={() => setConfirmReset(true)}>
            <RotateCcw size={13} /> {t('permissions.resetPermissions')}
          </button>
        )}
      </div>

      {error && <p className="update-error" role="alert">{error}</p>}
    </section>
  );
}
