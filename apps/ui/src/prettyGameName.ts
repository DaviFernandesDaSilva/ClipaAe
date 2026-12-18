/**
 * Human-readable game names for executable filenames. Mirrors
 * `pretty_game_name` in crates/common/src/lib.rs — keep both in sync
 * when adding a game.
 */
const PRETTY_NAMES: Record<string, string> = {
  'valorant-win64-shipping.exe': 'VALORANT',
  'valorant.exe': 'VALORANT',
  'league of legends.exe': 'League of Legends',
  'cs2.exe': 'Counter-Strike 2',
  'fortniteclient-win64-shipping.exe': 'Fortnite',
  'r5apex.exe': 'Apex Legends',
  'overwatch.exe': 'Overwatch',
  'rocketleague.exe': 'Rocket League',
  'gta5.exe': 'GTA V',
  'marvel-win64-shipping.exe': 'Marvel Rivals',
  'fc26.exe': 'EA Sports FC 26',
  'fc27.exe': 'EA Sports FC 27',
  'rainbowsix.exe': 'Rainbow Six Siege',
  'robloxplayerbeta.exe': 'Roblox',
  'brawlhalla.exe': 'Brawlhalla',
  'le mans ultimate.exe': 'Le Mans Ultimate',
  'acs.exe': 'Assetto Corsa',
  'assettocorsa.exe': 'Assetto Corsa',
  'hollow knight silksong.exe': 'Hollow Knight: Silksong',
  'hollow knight.exe': 'Hollow Knight',
  'eldenring.exe': 'Elden Ring',
  'cyberpunk2077.exe': 'Cyberpunk 2077',
  'bg3.exe': "Baldur's Gate 3",
  'bg3_dx11.exe': "Baldur's Gate 3",
  'rdr2.exe': 'Red Dead Redemption 2',
  'witcher3.exe': 'The Witcher 3',
  'stardew valley.exe': 'Stardew Valley',
  'terraria.exe': 'Terraria',
  'hades2.exe': 'Hades II',
  'risk of rain 2.exe': 'Risk of Rain 2',
  'palworld-win64-shipping.exe': 'Palworld',
  'helldivers2.exe': 'Helldivers 2',
  'b1-win64-shipping.exe': 'Black Myth: Wukong',
  'minecraft.windows.exe': 'Minecraft',
  'dead cells.exe': 'Dead Cells',
  'celeste.exe': 'Celeste',
  'gta5_enhanced.exe': 'GTA V Enhanced',
  'deadbydaylight-win64-shipping.exe': 'Dead by Daylight',
};

export function prettyGameName(exe: string): string {
  const known = PRETTY_NAMES[exe.toLowerCase()];
  if (known) return known;
  // Unknown exe: drop the suffix and capitalise, so "brave.exe" reads
  // as "Brave" instead of a raw lowercase name.
  const base = exe.replace(/\.exe$/i, '');
  return base.charAt(0).toUpperCase() + base.slice(1);
}

/** The mapped display name, or undefined when the game is not in the map. */
export function knownGameName(exe: string): string | undefined {
  return PRETTY_NAMES[exe.toLowerCase()];
}

const EXES_BY_PRETTY: Record<string, string[]> = {};
for (const [exe, name] of Object.entries(PRETTY_NAMES)) {
  (EXES_BY_PRETTY[name.toLowerCase()] ??= []).push(exe);
}

/** Executables whose display name is `name` (inverse of the map above). */
export function exesForPrettyName(name: string): string[] {
  return EXES_BY_PRETTY[name.trim().toLowerCase()] ?? [];
}
