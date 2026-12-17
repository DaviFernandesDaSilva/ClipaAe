import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import type { Language } from './types';
import { extraEn, extraPtBR } from './locales-extra';

export type TranslationKey = keyof typeof en;

const baseEn = {
  // Common
  'common.cancel': 'Cancel',
  'common.save': 'Save',
  'common.close': 'Close',
  'common.delete': 'Delete',
  'common.retry': 'Retry',
  'common.loading': 'Loading…',
  'common.off': 'Off',
  'common.on': 'On',
  'common.none': 'None',
  'common.default': 'Default',
  'common.browse': 'Browse',
  'common.refresh': 'Refresh',
  'common.preview': 'Preview',
  'common.seconds': '{count}s',
  'common.minutes': '{count} min',
  // Settings shell
  'settings.title': 'Settings',
  'settings.save': 'Save settings',
  'settings.saving': 'Saving…',
  'settings.unsaved': 'Unsaved changes',
  'settings.section.general': 'General',
  'settings.section.appearance': 'Appearance',
  'settings.section.capture': 'Capture',
  'settings.section.clips': 'Clips',
  'settings.section.recording': 'Recording',
  'settings.section.audio': 'Audio',
  'settings.section.notifications': 'Notifications',
  'settings.section.updates': 'Updates',
  'settings.section.permissions': 'Permissions',
  'settings.theme': 'Theme',
  'settings.theme.system': 'System',
  'settings.theme.light': 'Light',
  'settings.theme.dark': 'Dark',
  'settings.language': 'Language',
  'settings.language.help': 'Interface language for the library, tray and notifications.',
  'settings.notify': 'Notify when a clip is saved',
  'settings.notify.help': 'Show a Windows notification and play a sound when a clip or recording finishes saving.',
  'settings.clipSound': 'Clip sound',
  'settings.clipSound.help': 'Sound played when a clip or recording finishes saving.',
  'settings.clipSound.preview': 'Preview',
  'sound.classic': 'Classic',
  'sound.click': 'Click',
  'sound.chime': 'Chime',
  'sound.bell': 'Bell',
  'sound.deep': 'Deep',
  'sound.none': 'None',
  'settings.subtitle': 'Recording, audio and app preferences.',
  'settings.close': 'Close settings',
  'settings.categories': 'Settings categories',
  'settings.tab.clipping': 'Clipping',
  'settings.tab.recording': 'Video recording',
  'settings.tab.general': 'General',
  'settings.tab.library': 'Library',
  'settings.replay.title': 'Replay & shortcut',
  'settings.replay.help': 'Choose how much of the last play to keep and how to save it.',
  'settings.replay.length': 'Replay length',
  'settings.replay.custom': '{value}s (custom)',
  'settings.replay.memoryHelp': 'Replay memory limit: 512 MiB. High quality settings or clips being saved may reduce the available replay length.',
  'settings.hotkey.save': 'Save shortcut',
  'settings.hotkey.press': 'Press key combination... (Esc cancels)',
  'settings.hotkey.pressShort': 'Press a shortcut…',
  'settings.hotkey.listening': 'Listening',
  'settings.hotkey.change': 'Change',
  'settings.hotkey.unsupported': 'Unsupported key — try A-Z, 0-9, F1-F12, or standard punctuation keys.',
  'settings.video.title': 'Video quality',
  'settings.video.resolution': 'Output resolution',
  'settings.video.native': 'Native',
  'settings.video.fps': 'Frame rate',
  'settings.sameAsClips': 'Same as clips',
  'settings.recordingShortcut': 'Recording shortcut',
  'settings.recordingShortcut.aria': 'Change Start / Stop Recording shortcut',
  'settings.clipsFolder': 'Clips folder',
  'settings.browse': 'Browse...',
  'settings.libraryPreview': 'Recording is not available in this preview yet. Choose a clips folder to browse, edit and export existing MP4 files.',
  'settings.capture.title': 'Capture source',
  'settings.capture.mode': 'Capture mode',
  'settings.capture.selectedWindow': 'Selected window',
  'settings.capture.games': 'Games',
  'settings.capture.screen': 'Screen',
  'settings.capture.activeWindow': 'Active window',
  'settings.capture.helpPortal': 'Choose a window in the system sharing dialog. ClipaAe keeps recording that window when you switch apps. Your desktop controls which windows can be shared.',
  'settings.capture.helpGames': 'Captures only the game window when you switch apps. Minimizing pauses the clipper. Restore the game to start a new replay history.',
  'settings.capture.helpScreen': 'Records everything visible on your primary display, including other apps and notifications. Switching apps keeps the replay history.',
  'settings.capture.helpWindow': 'Records the focused window. Switching apps changes the recording target.',
  'settings.capture.chooseWindow': 'Choose recording window…',
  'settings.games.title': 'Games to capture ({count})',
  'settings.games.remove': 'Remove {game}',
  'settings.theme.help': 'System follows your device appearance. Theme changes apply immediately.',
  'settings.startup': 'Startup',
  'settings.startup.windows': 'Start Clipper with Windows',
  'settings.startup.login': 'Start Clipper at login',
  'settings.startup.help': 'Runs quietly in system tray on login',
  'settings.startup.ariaWindows': 'Start recorder with Windows',
  'settings.startup.ariaLogin': 'Start recorder at login',
  'settings.notify.help2': 'Shows a Windows notification after each clip or recording is saved',
  'settings.clipSound.help2': 'Played when a clip or recording finishes saving',
  'settings.reviewAudio': 'Review audio settings',
  'settings.fixAudio': 'Fix audio settings to save',
  'settings.saved': '✓ Saved',
  'settings.saveError': "Couldn't save",
  'audio.title': 'Audio',
  'audio.helpSystem': 'Keep system, chat and microphone audio on their own tracks.',
  'audio.helpGame': 'Keep game, chat and microphone audio on their own tracks.',
  'audio.separateBy': 'Separate audio by',
  'audio.devices': 'Audio devices',
  'audio.applications': 'Applications',
  'audio.checkError': 'Could not check application audio support. Reopen Settings to retry.',
  'audio.winBuild': 'Application audio requires Windows build 20348 or later. Use audio devices on this system.',
  'audio.unavailable': 'Application audio is unavailable in the current audio session. Use audio devices or check the native capture runtime.',
  'audio.checking': 'Checking application audio support…',
  'audio.noteScreen': 'The Game track records all audio from the default playback device during screen capture. Chat is also captured separately and may be present in both tracks.',
  'audio.noteGame': 'Game audio follows the recorded application and its child processes. Chat uses an executable name, so title changes and restarts are handled automatically. No separate playback devices are needed.',
  'audio.noteApps': 'Game and chat audio are captured separately by application. Choose chat from the list of running applications.',
  'audio.gameAudio': 'Game audio',
  'audio.systemAudio': 'System audio',
  'audio.systemAudioDefault': 'System audio (Default Playback Device)',
  'audio.recordedApp': 'Recorded application',
  'audio.gameAppLabel': 'Game audio application',
  'audio.gameAppPlaceholder': "Choose the game's audio application",
  'audio.gameAppHelp': 'Play audio in your game, then refresh applications. The system window dialog does not identify its audio stream.',
  'audio.chatApp': 'Chat application',
  'audio.chatPlaceholderWin': 'Off — enter an app.exe',
  'audio.chatPlaceholder': 'Off — choose an application identifier',
  'audio.refreshApps': 'Refresh applications',
  'audio.chatInvalidWin': 'Enter an executable filename such as Chat.exe, without a file path or window title.',
  'audio.chatInvalid': 'Choose an application identifier, without a file path.',
  'audio.notRunning': '{app} is not running. Chat audio will connect when it opens.',
  'audio.noteMac': 'System audio includes all applications. Choose Applications above to separate game and chat audio.',
  'audio.noteDevices': 'Route the game and chat app to different playback devices in your sound settings. Apps sharing an output cannot be separated in this mode.',
  'audio.sameOutput': 'Game and chat use the same playback device. Both tracks may contain the same audio.',
  'audio.defaultPlayback': 'Default Playback Device',
  'audio.offDisabled': 'Off (Disabled)',
  'audio.defaultSuffix': ' (Default)',
  'audio.chatAudio': 'Chat audio',
  'audio.mic': 'Microphone',
  'audio.defaultMic': 'Default Microphone',
  'audio.currentRecorder': 'Current recorder: {message}',
};

const basePtBR: Record<keyof typeof baseEn, string> = {
  'common.cancel': 'Cancelar',
  'common.save': 'Salvar',
  'common.close': 'Fechar',
  'common.delete': 'Excluir',
  'common.retry': 'Tentar de novo',
  'common.loading': 'Carregando…',
  'common.off': 'Desligado',
  'common.on': 'Ligado',
  'common.none': 'Nenhum',
  'common.default': 'Padrão',
  'common.browse': 'Procurar',
  'common.refresh': 'Atualizar',
  'common.preview': 'Ouvir',
  'common.seconds': '{count}s',
  'common.minutes': '{count} min',
  'settings.title': 'Configurações',
  'settings.save': 'Salvar configurações',
  'settings.saving': 'Salvando…',
  'settings.unsaved': 'Alterações não salvas',
  'settings.section.general': 'Geral',
  'settings.section.appearance': 'Aparência',
  'settings.section.capture': 'Captura',
  'settings.section.clips': 'Clips',
  'settings.section.recording': 'Gravação',
  'settings.section.audio': 'Áudio',
  'settings.section.notifications': 'Notificações',
  'settings.section.updates': 'Atualizações',
  'settings.section.permissions': 'Permissões',
  'settings.theme': 'Tema',
  'settings.theme.system': 'Sistema',
  'settings.theme.light': 'Claro',
  'settings.theme.dark': 'Escuro',
  'settings.language': 'Idioma',
  'settings.language.help': 'Idioma da interface, da bandeja e das notificações.',
  'settings.notify': 'Notificar quando um clip salvar',
  'settings.notify.help': 'Mostra uma notificação do Windows e toca um som quando um clip ou gravação termina de salvar.',
  'settings.clipSound': 'Som do clip',
  'settings.clipSound.help': 'Som tocado quando um clip ou gravação termina de salvar.',
  'settings.clipSound.preview': 'Ouvir',
  'sound.classic': 'Clássico',
  'sound.click': 'Clique',
  'sound.chime': 'Sininhos',
  'sound.bell': 'Sino',
  'sound.deep': 'Grave',
  'sound.none': 'Nenhum',
  'settings.subtitle': 'Gravação, áudio e preferências do app.',
  'settings.close': 'Fechar configurações',
  'settings.categories': 'Categorias de configurações',
  'settings.tab.clipping': 'Clips',
  'settings.tab.recording': 'Gravação de vídeo',
  'settings.tab.general': 'Geral',
  'settings.tab.library': 'Biblioteca',
  'settings.replay.title': 'Replay e atalho',
  'settings.replay.help': 'Escolha quanto da última jogada guardar e como salvar.',
  'settings.replay.length': 'Duração do replay',
  'settings.replay.custom': '{value}s (personalizado)',
  'settings.replay.memoryHelp': 'Limite de memória do replay: 512 MiB. Qualidade alta ou clips salvando podem reduzir a duração disponível.',
  'settings.hotkey.save': 'Atalho para salvar',
  'settings.hotkey.press': 'Pressione a combinação... (Esc cancela)',
  'settings.hotkey.pressShort': 'Pressione um atalho…',
  'settings.hotkey.listening': 'Ouvindo',
  'settings.hotkey.change': 'Alterar',
  'settings.hotkey.unsupported': 'Tecla não suportada — tente A-Z, 0-9, F1-F12 ou pontuações comuns.',
  'settings.video.title': 'Qualidade de vídeo',
  'settings.video.resolution': 'Resolução de saída',
  'settings.video.native': 'Nativa',
  'settings.video.fps': 'Taxa de quadros',
  'settings.sameAsClips': 'Igual aos clips',
  'settings.recordingShortcut': 'Atalho de gravação',
  'settings.recordingShortcut.aria': 'Alterar atalho de iniciar/parar gravação',
  'settings.clipsFolder': 'Pasta dos clips',
  'settings.browse': 'Procurar...',
  'settings.libraryPreview': 'A gravação ainda não está disponível nesta prévia. Escolha uma pasta de clips para navegar, editar e exportar arquivos MP4 existentes.',
  'settings.capture.title': 'Fonte de captura',
  'settings.capture.mode': 'Modo de captura',
  'settings.capture.selectedWindow': 'Janela selecionada',
  'settings.capture.games': 'Jogos',
  'settings.capture.screen': 'Tela',
  'settings.capture.activeWindow': 'Janela ativa',
  'settings.capture.helpPortal': 'Escolha uma janela no diálogo de compartilhamento do sistema. O ClipaAe continua gravando essa janela ao trocar de app. Seu ambiente controla quais janelas podem ser compartilhadas.',
  'settings.capture.helpGames': 'Captura só a janela do jogo ao trocar de app. Minimizar pausa o clipper. Restaure o jogo para começar um novo histórico de replay.',
  'settings.capture.helpScreen': 'Grava tudo que aparece no monitor principal, incluindo outros apps e notificações. Trocar de app mantém o histórico de replay.',
  'settings.capture.helpWindow': 'Grava a janela em foco. Trocar de app muda o alvo da gravação.',
  'settings.capture.chooseWindow': 'Escolher janela de gravação…',
  'settings.games.title': 'Jogos para capturar ({count})',
  'settings.games.remove': 'Remover {game}',
  'settings.theme.help': 'Sistema segue a aparência do aparelho. O tema muda na hora.',
  'settings.startup': 'Inicialização',
  'settings.startup.windows': 'Iniciar o Clipper com o Windows',
  'settings.startup.login': 'Iniciar o Clipper no login',
  'settings.startup.help': 'Roda quieto na bandeja do sistema ao entrar',
  'settings.startup.ariaWindows': 'Iniciar gravador com o Windows',
  'settings.startup.ariaLogin': 'Iniciar gravador no login',
  'settings.notify.help2': 'Mostra uma notificação do Windows depois que cada clip ou gravação salva',
  'settings.clipSound.help2': 'Toca quando um clip ou gravação termina de salvar',
  'settings.reviewAudio': 'Revisar configurações de áudio',
  'settings.fixAudio': 'Corrija o áudio para salvar',
  'settings.saved': '✓ Salvo',
  'settings.saveError': 'Não foi possível salvar',
  'audio.title': 'Áudio',
  'audio.helpSystem': 'Mantenha o áudio do sistema, do chat e do microfone em trilhas separadas.',
  'audio.helpGame': 'Mantenha o áudio do jogo, do chat e do microfone em trilhas separadas.',
  'audio.separateBy': 'Separar áudio por',
  'audio.devices': 'Dispositivos de áudio',
  'audio.applications': 'Aplicativos',
  'audio.checkError': 'Não foi possível verificar o suporte a áudio por aplicativo. Reabra as Configurações para tentar de novo.',
  'audio.winBuild': 'Áudio por aplicativo exige Windows build 20348 ou mais recente. Use dispositivos de áudio neste sistema.',
  'audio.unavailable': 'Áudio por aplicativo indisponível na sessão de áudio atual. Use dispositivos de áudio ou verifique o runtime de captura.',
  'audio.checking': 'Verificando suporte a áudio por aplicativo…',
  'audio.noteScreen': 'A trilha do jogo grava todo o áudio do dispositivo de reprodução padrão durante a captura de tela. O chat também é capturado separado e pode aparecer nas duas trilhas.',
  'audio.noteGame': 'O áudio do jogo segue o aplicativo gravado e seus processos filhos. O chat usa o nome do executável, então mudanças de título e reinícios são tratados automaticamente. Não precisa de dispositivos de reprodução separados.',
  'audio.noteApps': 'Áudio do jogo e do chat são capturados separados por aplicativo. Escolha o chat na lista de aplicativos abertos.',
  'audio.gameAudio': 'Áudio do jogo',
  'audio.systemAudio': 'Áudio do sistema',
  'audio.systemAudioDefault': 'Áudio do sistema (dispositivo padrão)',
  'audio.recordedApp': 'Aplicativo gravado',
  'audio.gameAppLabel': 'Aplicativo de áudio do jogo',
  'audio.gameAppPlaceholder': 'Escolha o aplicativo de áudio do jogo',
  'audio.gameAppHelp': 'Toque áudio no jogo e atualize os aplicativos. O diálogo de janela do sistema não identifica o fluxo de áudio.',
  'audio.chatApp': 'Aplicativo de chat',
  'audio.chatPlaceholderWin': 'Desligado — digite um app.exe',
  'audio.chatPlaceholder': 'Desligado — escolha um identificador de aplicativo',
  'audio.refreshApps': 'Atualizar aplicativos',
  'audio.chatInvalidWin': 'Digite o nome do executável, como Chat.exe, sem caminho de arquivo ou título de janela.',
  'audio.chatInvalid': 'Escolha um identificador de aplicativo, sem caminho de arquivo.',
  'audio.notRunning': '{app} não está aberto. O áudio do chat conecta quando ele abrir.',
  'audio.noteMac': 'O áudio do sistema inclui todos os aplicativos. Escolha Aplicativos acima para separar jogo e chat.',
  'audio.noteDevices': 'Direcione o jogo e o app de chat para dispositivos de reprodução diferentes nas configurações de som. Apps na mesma saída não podem ser separados neste modo.',
  'audio.sameOutput': 'Jogo e chat usam o mesmo dispositivo de reprodução. As duas trilhas podem conter o mesmo áudio.',
  'audio.defaultPlayback': 'Dispositivo de reprodução padrão',
  'audio.offDisabled': 'Desligado',
  'audio.defaultSuffix': ' (padrão)',
  'audio.chatAudio': 'Áudio do chat',
  'audio.mic': 'Microfone',
  'audio.defaultMic': 'Microfone padrão',
  'audio.currentRecorder': 'Gravador atual: {message}',
};

const en = { ...baseEn, ...extraEn };

const ptBR: Record<TranslationKey, string> = { ...basePtBR, ...extraPtBR };

const dictionaries: Record<Language, Record<TranslationKey, string>> = {
  'pt-BR': ptBR,
  en,
};

export function translate(language: Language, key: TranslationKey, vars?: Record<string, string | number>): string {
  let text = dictionaries[language][key] ?? en[key] ?? key;
  if (vars) {
    for (const [name, value] of Object.entries(vars)) {
      text = text.replaceAll(`{${name}}`, String(value));
    }
  }
  return text;
}

interface LanguageContextValue {
  language: Language;
  setLanguage: (language: Language) => void;
}

const LanguageContext = createContext<LanguageContextValue>({
  language: 'pt-BR',
  setLanguage: () => {},
});

let activeLanguage: Language = 'pt-BR';

/** Locale for Intl date/number formatting outside React components. */
export function activeLocale(): string {
  return activeLanguage;
}

export function LanguageProvider({ initial, children }: { initial?: Language; children: ReactNode }) {
  const [language, setLanguageState] = useState<Language>(initial ?? 'pt-BR');
  const setLanguage = useCallback((next: Language) => {
    activeLanguage = next;
    setLanguageState(next);
  }, []);
  useEffect(() => {
    activeLanguage = language;
    document.documentElement.lang = language;
  }, [language]);
  const value = useMemo(() => ({ language, setLanguage }), [language, setLanguage]);
  return <LanguageContext.Provider value={value}>{children}</LanguageContext.Provider>;
}

export function useLanguage(): LanguageContextValue {
  return useContext(LanguageContext);
}

export function useT() {
  const { language } = useLanguage();
  return useCallback(
    (key: TranslationKey, vars?: Record<string, string | number>) => translate(language, key, vars),
    [language],
  );
}
