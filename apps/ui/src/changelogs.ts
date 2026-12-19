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
  const entry = changelogs[currentVersion];
  return entry ? { show: true, markSeen: false, entry } : { show: false, markSeen: true };
}
