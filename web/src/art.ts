const box = (x: number, y: number, w: number, h: number, r: number) =>
  `M${x + r} ${y}H${x + w - r}A${r} ${r} 0 0 1 ${x + w} ${y + r}V${y + h - r}A${r} ${r} 0 0 1 ${x + w - r} ${y + h}H${x + r}A${r} ${r} 0 0 1 ${x} ${y + h - r}V${y + r}A${r} ${r} 0 0 1 ${x + r} ${y}Z`;
const dot = (x: number, y: number, r: number) => `M${x - r} ${y}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0Z`;

/** Two shapes on a coloured tile. `stroke` draws the second shape as a line of that width. */
export type Look = { tile: string; a: string; aFill: string; b: string; bFill: string; stroke?: number };

const git: Look = {
  tile: "#A92C1C",
  a: "M31 37H39V63H31ZM61 40H69V43A16 16 0 0 1 53 59H40V51H53A8 8 0 0 0 61 43Z",
  aFill: "#FFB4A2",
  b: dot(35, 27, 10) + dot(35, 73, 10) + dot(65, 30, 10),
  bFill: "#FFFFFF",
};
const mail: Look = { tile: "#33486B", a: box(16, 27, 68, 48, 8), aFill: "#FFFFFF", b: "M22 35L50 57L78 35", bFill: "#33486B", stroke: 7 };
const feed: Look = {
  tile: "#DE6B14",
  a: "M23 47A30 30 0 0 1 53 77H42A19 19 0 0 0 23 58ZM23 23A54 54 0 0 1 77 77H66A43 43 0 0 0 23 34Z",
  aFill: "#FFFFFF",
  b: dot(30, 70, 7),
  bFill: "#FFFFFF",
};
const terminal: Look = { tile: "#17191C", a: "M22 28L48 50L22 72V59L33 50L22 41Z", aFill: "#FFFFFF", b: box(53, 62, 27, 10, 2), bFill: "#55D38A" };
const page: Look = {
  tile: "#DFE5ED",
  a: box(24, 18, 52, 64, 6),
  aFill: "#FFFFFF",
  b: box(34, 29, 32, 9, 2) + box(34, 45, 32, 4, 2) + box(34, 54, 32, 4, 2) + box(34, 63, 20, 4, 2),
  bFill: "#2D3D59",
};
export const photos: Look = { tile: "#2C6E8F", a: "M16 74L41 38L56 59L64 49L84 74Z", aFill: "#FFFFFF", b: dot(67, 31, 8), bFill: "#FFD27A" };
export const vault: Look = {
  tile: "#1F4FA3",
  a: "M50 17L78 27V49C78 66 66 78 50 84C34 78 22 66 22 49V27Z",
  aFill: "#FFFFFF",
  b: dot(50, 45, 8) + "M46 48H54L57 65H43Z",
  bFill: "#1F4FA3",
};
const bookmark: Look = {
  tile: "#6A4BA6",
  a: "M31 19H69A4 4 0 0 1 73 23V82L50 65L27 82V23A4 4 0 0 1 31 19Z",
  aFill: "#FFFFFF",
  b: "M39 36H61M39 48H53",
  bFill: "#6A4BA6",
  stroke: 6,
};
export const film: Look = { tile: "#3A2A5E", a: box(18, 26, 64, 48, 9), aFill: "#FFFFFF", b: "M43 38L62 50L43 62Z", bFill: "#7A4FC9" };
export const music: Look = {
  tile: "#B8336A",
  a: "M40 27L74 20V31L49 36V69H40Z",
  aFill: "#FFFFFF",
  b: dot(37, 69, 12) + dot(65, 62, 9) + "M66 28H74V62H66Z",
  bFill: "#FFFFFF",
};
const pulse: Look = { tile: "#14785A", a: "", aFill: "none", b: "M15 53H32L42 28L56 74L65 53H85", bFill: "#FFFFFF", stroke: 9 };
const bell: Look = {
  tile: "#2F7F79",
  a: "M50 19C36 19 29 30 29 43C29 58 22 62 22 68H78C78 62 71 58 71 43C71 30 64 19 50 19Z",
  aFill: "#FFFFFF",
  b: "M42 76a8 8 0 0 0 16 0Z",
  bFill: "#BFE8E2",
};
const home: Look = { tile: "#2A83B8", a: "M50 19L83 48H74V79H26V48H17Z", aFill: "#FFFFFF", b: "M43 79V60A7 7 0 0 1 57 60V79Z", bFill: "#2A83B8" };
export const cloud: Look = { tile: "#2461A8", a: "M33 70A15 15 0 0 1 32 40A20 20 0 0 1 70 43A14 14 0 0 1 69 70Z", aFill: "#FFFFFF", b: "", bFill: "none" };
export const pot: Look = {
  tile: "#C4562B",
  a: "M24 46H76V66A12 12 0 0 1 64 78H36A12 12 0 0 1 24 66Z",
  aFill: "#FFFFFF",
  b: "M20 38H80M50 38V29",
  bFill: "#FFE1D2",
  stroke: 7,
};
const note: Look = { tile: "#E8C24A", a: box(24, 21, 52, 58, 7), aFill: "#FFFFFF", b: "M35 38H65M35 50H65M35 62H53", bFill: "#8A6A0A", stroke: 5 };

const key: Look = {
  tile: "#22525C",
  a: "M46 44H82V56H76V67H65V56H46Z",
  aFill: "#FFFFFF",
  b: dot(34, 50, 12),
  bFill: "#FFFFFF",
  stroke: 9,
};

const folder: Look = {
  tile: "#4A6478",
  a: "M18 30A6 6 0 0 1 24 24H42L50 32H76A6 6 0 0 1 82 38V43H18Z",
  aFill: "#C9D8E3",
  b: box(18, 40, 64, 36, 6),
  bFill: "#FFFFFF",
};

const looks: [RegExp, Look][] = [
  [/^folder:/, folder],
  [/opencode|shell|terminal/, terminal],
  [/pocket-id/, key],
  [/git|gitea|forgejo|code/, git],
  [/mail|stalwart|smtp/, mail],
  [/flux|rss|feed/, feed],
  [/immich|photo|pixel|gallery/, photos],
  [/vault|warden|pass/, vault],
  [/link|bookmark|wallabag|karakeep|shiori/, bookmark],
  [/jellyfin|plex|film|movie|tube/, film],
  [/navidrome|music|audio/, music],
  [/kuma|uptime|gatus|monitor/, pulse],
  [/gotify|notif/, bell],
  [/home/, home],
  [/cloud|files|sync|drive/, cloud],
  [/mealie|recipe|tandoor|food/, pot],
  [/note|memos|wiki|trilium|journal|doku/, note],
  [/zola|site|blog|paper|page|docs|whoami/, page],
];
export const wall = [git, page, feed, terminal, photos, mail, vault, film, bookmark, music, pulse, note, home, pot, cloud, bell];

const tiles = ["#0F6E4F", "#33486B", "#A3441F", "#6A4BA6", "#17647A", "#9A2F55", "#4C5B1E", "#5B4636"];
/** Apps that aren't known get their first letter on a colour that is always the same. */
export function lookOf(name: string): Look | { tile: string; letter: string } {
  const known = looks.find(([words]) => words.test(name));
  if (known) return known[1];
  let sum = 0;
  for (const c of name) sum = (sum * 31 + c.charCodeAt(0)) >>> 0;
  return { tile: tiles[sum % tiles.length], letter: name.charAt(0).toUpperCase() };
}

export const glyphs = {
  home: "M3.5 9.2L10 3.5l6.5 5.7V16a.8.8 0 0 1-.8.8H4.3a.8.8 0 0 1-.8-.8zM8 16.6v-5h4v5",
  catalog: "M4 7h12l-.9 9.5H4.9zM7 9.2V6a3 3 0 0 1 6 0v3.2",
  backups: "M3.5 4h13v3.4h-13zM4.7 7.4v8.4h10.6V7.4M8 10.6h4",
  activity: "M2.5 10.5H6L8.4 4l3.4 12 2.2-5.5h3.5",
  agents: "M10 2.8v2.4M5 5.2h10A1.8 1.8 0 0 1 16.8 7v7A1.8 1.8 0 0 1 15 15.8H5A1.8 1.8 0 0 1 3.2 14V7A1.8 1.8 0 0 1 5 5.2zM7.3 9.4v1.6M12.7 9.4v1.6",
  restart: "M16.5 10a6.5 6.5 0 1 1-2-4.7M16.5 2.5v4h-4",
  stop: "M5 5h10v10H5z",
  back: "M12 4l-6 6 6 6",
  check: "M4 10.8l3.8 3.8L16 5.8",
  alert: "M10 4v7.5M10 15.8v.1",
  close: "M5 5l10 10M15 5L5 15",
  undo: "M4 8h8a4.5 4.5 0 0 1 0 9H7M7.5 4.5L4 8l3.5 3.5",
  clock: "M10 3.5a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0-13zM10 6.5V10l2.3 1.5",
  phone: "M7 2.8h6a1.5 1.5 0 0 1 1.5 1.5v11.4a1.5 1.5 0 0 1-1.5 1.5H7a1.5 1.5 0 0 1-1.5-1.5V4.3A1.5 1.5 0 0 1 7 2.8zM9 14.8h2",
  person: "M10 3.6a3 3 0 1 0 0 6a3 3 0 1 0 0-6zM4.5 16.5a5.5 5.5 0 0 1 11 0",
  copy: "M7.5 7.5h9v9h-9zM12.5 7.5v-4h-9v9h4",
};
