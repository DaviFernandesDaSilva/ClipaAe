/**
 * Per-version "What's new" notes shown once after an update.
 *
 * Release checklist: add the new version's entry here before tagging
 * (see docs/RELEASE.md). Versions without an entry show nothing.
 */
export interface ChangelogItem {
  /** lucide-react icon name, resolved in WhatsNewModal. */
  icon?: string;
  pt: string;
  en: string;
}

export interface ChangelogEntry {
  items: ChangelogItem[];
}

export const CHANGELOGS: Record<string, ChangelogEntry> = {
  '0.2.2': {
    items: [
      {
        icon: 'Zap',
        pt: 'Clipar não trava mais o jogo, mesmo quando o clip precisa de recorte em placas que geram poucos keyframes',
        en: 'Clipping no longer makes the game stutter, even when the clip needs trimming on cards that produce few keyframes',
      },
      {
        icon: 'BellRing',
        pt: 'O som do clip toca na hora que você aperta o atalho, e o aviso de salvando só aparece quando demora',
        en: 'The clip sound plays the moment you hit the hotkey, and the saving notice only shows up when it takes a while',
      },
      {
        icon: 'Sparkles',
        pt: 'A notificação na tela ficou menor e cobre menos do jogo',
        en: 'The on-screen notification is smaller now and covers less of the game',
      },
    ],
  },
  '0.2.1': {
    items: [
      {
        icon: 'Save',
        pt: 'Clip no tamanho configurado, mesmo em placas que geram poucos keyframes, sem minutos a mais',
        en: 'Clips now match the length you set, even on cards that produce few keyframes, with no extra minutes',
      },
      {
        icon: 'ShieldCheck',
        pt: 'Biblioteca e configurações protegidas: pasta inacessível ou arquivo danificado não apaga seus favoritos nem seus ajustes',
        en: 'Library and settings protected: an unreachable folder or a damaged file no longer wipes your favorites or your settings',
      },
      {
        icon: 'BellRing',
        pt: 'Quando algo falha, o app mostra o motivo e deixa tentar de novo, em vez de fingir que está tudo bem',
        en: 'When something fails, the app shows why and lets you retry, instead of pretending everything is fine',
      },
      {
        icon: 'AudioLines',
        pt: 'O áudio do sistema segue o dispositivo onde o som está tocando e avisa quando não ouve sinal',
        en: 'System audio follows the device where sound is actually playing and warns you when it hears nothing',
      },
    ],
  },
  '0.2.0': {
    items: [
      {
        icon: 'Gamepad2',
        pt: 'Jogo minimizado ou em alt-tab de tela cheia agora é detectado, e o app mostra o estado real da detecção',
        en: 'Minimized games and full-screen alt-tab are now detected, and the app shows the real detection state',
      },
      {
        icon: 'AudioLines',
        pt: 'Eco do Discord na captura de tela corrigido: o chat não entra mais em dobro nas faixas',
        en: 'Discord echo in screen capture fixed: chat no longer lands twice across the tracks',
      },
      {
        icon: 'Sparkles',
        pt: 'Novo ganho do microfone nas configurações de áudio, de 0% a 200%, com medidor de nível',
        en: 'New microphone gain in the audio settings, from 0% to 200%, with a level meter',
      },
      {
        icon: 'Save',
        pt: 'Clip salvo abre com o som principal direto em qualquer player, sem precisar trocar de faixa',
        en: 'Saved clips now open with the main sound right away in any player, no track switching needed',
      },
      {
        icon: 'Zap',
        pt: 'Novo diagnóstico copiável: jogo não detectado ou áudio estranho, copie o motivo exato e envie ao desenvolvedor',
        en: 'New copyable diagnostic: game not detected or odd audio, copy the exact reason and send it to the developer',
      },
    ],
  },
  '0.1.7': {
    items: [
      {
        icon: 'ChartColumn',
        pt: 'Novo: estatísticas anônimas de uso. Só contagem de aberturas e de clips salvos, um sinal de que o app está aberto, a versão do app e um código aleatório da instalação. Nenhum dado pessoal, e dá pra desligar nas Configurações, na aba Suporte',
        en: 'New: anonymous usage statistics. Just app-open and saved-clip counts, a signal that the app is open, the app version and a random install code. No personal data, and you can turn it off in Settings, under Support',
      },
    ],
  },
  '0.1.6': {
    items: [
      {
        icon: 'Save',
        pt: 'O clip não se perde mais: se o Windows negar a escrita, o ClipaAe guarda o clip e explica o porquê',
        en: 'Clips no longer get lost: if Windows denies the write, ClipaAe keeps the clip and explains why',
      },
      {
        icon: 'ShieldCheck',
        pt: 'Jogo rodando como administrador agora é detectado, com botão pra reiniciar o ClipaAe como administrador',
        en: 'Games running as administrator are now detected, with a button to restart ClipaAe as administrator',
      },
      {
        icon: 'Sparkles',
        pt: 'Nova opção nas configurações: abrir sempre como administrador, pra quem joga com anti-cheat elevado',
        en: 'New settings option: always open as administrator, for games with elevated anti-cheat',
      },
    ],
  },
  '0.1.5': {
    items: [
      {
        icon: 'BellRing',
        pt: 'Jogo fora da lista? O ClipaAe avisa na tela e começa a gravar com um clique',
        en: 'Game not on the list? ClipaAe tells you on screen and starts recording with one click',
      },
      {
        icon: 'Zap',
        pt: 'Apertou o atalho num jogo novo? Ele entra sozinho e o ClipaAe começa a gravar',
        en: 'Hit the hotkey in a new game? It joins the list and ClipaAe starts recording',
      },
      {
        icon: 'Gamepad2',
        pt: 'Seletor de jogos renovado: só os apps grandes, com o ícone de cada um',
        en: 'New game picker: only the big apps, each with its own icon',
      },
      {
        icon: 'AudioLines',
        pt: 'Áudio em trilhas: som do jogo, chat de voz e microfone separados, sem digitar nome de programa',
        en: 'Audio in tracks: game sound, voice chat and mic apart, no typing program names',
      },
      {
        icon: 'Keyboard',
        pt: 'Clip sem jogo aberto agora avisa na hora, em vez de ficar em silêncio',
        en: 'Clipping with no game running now tells you right away, instead of staying silent',
      },
      {
        icon: 'Sparkles',
        pt: 'Mais jogos detectados de cara: Silksong, Elden Ring, Cyberpunk 2077 e outros',
        en: 'More games detected out of the box: Silksong, Elden Ring, Cyberpunk 2077 and more',
      },
    ],
  },
};

export interface WhatsNewDecision {
  /** Show the modal for the current version. */
  show: boolean;
  /** Record the current version as seen right away (silently). */
  markSeen: boolean;
  /** The changelog entry to display when `show` is true. */
  entry?: ChangelogEntry;
}

/** Numeric dotted-version compare: negative, zero, or positive. */
export function compareVersions(a: string, b: string): number {
  const pa = a.split('.').map((n) => Number.parseInt(n, 10) || 0);
  const pb = b.split('.').map((n) => Number.parseInt(n, 10) || 0);
  for (let i = 0; i < Math.max(pa.length, pb.length); i += 1) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
}

/**
 * Decide whether to show the "What's new" modal on startup.
 *
 * - Fresh install (`lastSeenVersion` empty, onboarding not done): the
 *   onboarding covers the welcome, so record the version silently.
 * - Config from before this feature (`lastSeenVersion` empty, onboarding
 *   done): treat as an update and show the current version's notes.
 * - Same or older version than last seen: nothing.
 * - Newer version without a changelog entry: record silently.
 */
export function whatsNewDecision(
  currentVersion: string,
  lastSeenVersion: string,
  onboardingDone: boolean,
  changelogs: Record<string, ChangelogEntry> = CHANGELOGS,
): WhatsNewDecision {
  if (!lastSeenVersion) {
    if (!onboardingDone) return { show: false, markSeen: true };
    const entry = changelogs[currentVersion];
    return entry ? { show: true, markSeen: false, entry } : { show: false, markSeen: true };
  }
  if (compareVersions(currentVersion, lastSeenVersion) <= 0) {
    return { show: false, markSeen: false };
  }
  // Fall back to the newest entry the user has not seen yet: a
  // patch release without its own entry must not swallow the notes
  // of the feature release right before it.
  const entry = newestUnseenEntry(currentVersion, lastSeenVersion, changelogs);
  return entry ? { show: true, markSeen: false, entry } : { show: false, markSeen: true };
}

function newestUnseenEntry(
  currentVersion: string,
  lastSeenVersion: string,
  changelogs: Record<string, ChangelogEntry>,
): ChangelogEntry | undefined {
  const candidates = Object.keys(changelogs)
    .filter((v) => compareVersions(v, currentVersion) <= 0 && compareVersions(v, lastSeenVersion) > 0)
    .sort((a, b) => compareVersions(b, a));
  return candidates.length > 0 ? changelogs[candidates[0]] : undefined;
}
