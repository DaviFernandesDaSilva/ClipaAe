import type { CaptureApplication } from './types';
import { prettyGameName } from './prettyGameName';

/**
 * Voice-chat applications the chat picker offers, by executable name.
 * The picker lists ONLY these apps (when open): browsers, editors and
 * games never appear, so choosing the chat app stays a one-glance
 * decision. Keys are lowercase executable filenames (Windows) or bundle
 * identifiers (macOS); values are the names people actually use.
 * Vencord/BetterDiscord run inside Discord.exe, so Discord covers them.
 */
const KNOWN_CHATS: Record<string, string> = {
  'discord.exe': 'Discord',
  'discordptb.exe': 'Discord PTB',
  'discordcanary.exe': 'Discord Canary',
  'vesktop.exe': 'Vesktop',
  'rustcord.exe': 'Rustcord',
  'ts3client_win64.exe': 'TeamSpeak 3',
  'ts3client_win32.exe': 'TeamSpeak 3',
  'teamspeak.exe': 'TeamSpeak',
  'mumble.exe': 'Mumble',
  'skype.exe': 'Skype',
  'telegram.exe': 'Telegram',
  'whatsapp.exe': 'WhatsApp',
  'element.exe': 'Element',
  'signal.exe': 'Signal',
  'ms-teams.exe': 'Microsoft Teams',
  'teams.exe': 'Microsoft Teams',
  'zoom.exe': 'Zoom',
  'slack.exe': 'Slack',
  'jitsi meet.exe': 'Jitsi Meet',
  'guilded.exe': 'Guilded',
  'com.hnc.discord': 'Discord',
  'com.teamspeak.teamspeak3': 'TeamSpeak 3',
  'info.mumble.mumble': 'Mumble',
  'com.microsoft.teams2': 'Microsoft Teams',
  'com.tinyspeck.slackmacgap': 'Slack',
  'us.zoom.xos': 'Zoom',
};

/** The friendly name of a known chat app, or undefined. */
export function knownChatName(exe: string): string | undefined {
  return KNOWN_CHATS[exe.toLowerCase()];
}

/** Display name for a chat-track executable: known name, else a cleaned-up filename. */
export function chatDisplayName(exe: string): string {
  return knownChatName(exe) ?? prettyGameName(exe);
}

export interface ChatCandidate {
  exe: string;
  /** Friendly chat-app name from the allowlist. */
  name: string;
  icon: string | null;
}

/**
 * The chat apps currently open, from the two running-application
 * sources the settings already have: windowed applications (real
 * icons) and the full process list. Only allowlisted chat apps are
 * returned — a known chat app running without a window (Discord
 * minimised to the tray is the common case) still appears, from the
 * process list alone. Sorted by name.
 */
export function mergeChatCandidates(
  windowed: CaptureApplication[],
  runningExecutables: string[],
): ChatCandidate[] {
  const byExe = new Map<string, ChatCandidate>();
  for (const app of windowed) {
    const name = knownChatName(app.exe);
    if (name === undefined) continue;
    byExe.set(app.exe.toLowerCase(), {
      exe: app.exe,
      name,
      icon: app.icon ?? null,
    });
  }
  for (const exe of runningExecutables) {
    const key = exe.toLowerCase();
    if (byExe.has(key)) continue;
    const name = knownChatName(exe);
    if (name === undefined) continue;
    byExe.set(key, { exe, name, icon: null });
  }
  return [...byExe.values()].sort((a, b) =>
    a.name.toLowerCase().localeCompare(b.name.toLowerCase()),
  );
}

/** True when the executable is in the running-process list. */
export function isExecutableRunning(executables: string[] | undefined, exe: string | null): boolean {
  if (!exe || !executables) return false;
  return executables.some((candidate) => candidate.toLowerCase() === exe.toLowerCase());
}
