import type { AppName } from "./api";

const box = (x: number, y: number, w: number, h: number, r: number) =>
  `M${x + r} ${y}H${x + w - r}A${r} ${r} 0 0 1 ${x + w} ${y + r}V${y + h - r}A${r} ${r} 0 0 1 ${x + w - r} ${y + h}H${x + r}A${r} ${r} 0 0 1 ${x} ${y + h - r}V${y + r}A${r} ${r} 0 0 1 ${x + r} ${y}Z`;
const dot = (x: number, y: number, r: number) =>
  `M${x - r} ${y}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0Z`;
const page = box(24, 18, 52, 64, 6);
const copy =
  box(34, 29, 32, 9, 2) + box(34, 45, 32, 4, 2) + box(34, 54, 32, 4, 2) + box(34, 63, 20, 4, 2);

/** Two shapes on a coloured tile. `stroke` draws the second shape as a line of that width. */
export type Look = {
  tile: string;
  a: string;
  aFill: string;
  b: string;
  bFill: string;
  stroke?: number;
  /** Colour in charts, where a pale tile would vanish. */
  bar: string;
};

const looks: Record<AppName, Look> = {
  Zola: { tile: "#DFE5ED", a: page, aFill: "#FFFFFF", b: copy, bFill: "#2D3D59", bar: "#8296B8" },
  Forgejo: {
    tile: "#A92C1C",
    a: "M31 37H39V63H31ZM61 40H69V43A16 16 0 0 1 53 59H40V51H53A8 8 0 0 0 61 43Z",
    aFill: "#FFB4A2",
    b: dot(35, 27, 10) + dot(35, 73, 10) + dot(65, 30, 10),
    bFill: "#FFFFFF",
    bar: "#A92C1C",
  },
  Stalwart: {
    tile: "#33486B",
    a: box(16, 27, 68, 48, 8),
    aFill: "#FFFFFF",
    b: "M22 35L50 57L78 35",
    bFill: "#33486B",
    stroke: 7,
    bar: "#4A648F",
  },
  Miniflux: {
    tile: "#DE6B14",
    a: "M23 47A30 30 0 0 1 53 77H42A19 19 0 0 0 23 58ZM23 23A54 54 0 0 1 77 77H66A43 43 0 0 0 23 34Z",
    aFill: "#FFFFFF",
    b: dot(30, 70, 7),
    bFill: "#FFFFFF",
    bar: "#DE6B14",
  },
  OpenCode: {
    tile: "#17191C",
    a: "M22 28L48 50L22 72V59L33 50L22 41Z",
    aFill: "#FFFFFF",
    b: box(53, 62, 27, 10, 2),
    bFill: "#55D38A",
    bar: "#2F9E6E",
  },
};
const rosePage: Look = { ...looks.Zola, tile: "#F3D3DF", bFill: "#8C2F53", bar: "#C9779A" };

/** Sites share one app, so every second one is rose to tell them apart. */
export const lookOf = (app: AppName, id = 1) => (app === "Zola" && id % 2 === 0 ? rosePage : looks[app]);
export const allLooks = [looks.Forgejo, looks.Zola, looks.Miniflux, looks.OpenCode, rosePage, looks.Stalwart];

export const glyphs = {
  store: "M4 7h12l-.9 9.5H4.9zM7 9.2V6a3 3 0 0 1 6 0v3.2",
  apps: "M3.5 3.5h5v5h-5zM11.5 3.5h5v5h-5zM3.5 11.5h5v5h-5zM11.5 11.5h5v5h-5z",
  backups: "M3.6 11a6.5 6.5 0 1 0 1.6-5.4L3.5 7.3M3.5 3.5v3.8h3.8M10 6.8V10l2.3 1.5",
  access: "M10 13.2a3.2 3.2 0 1 1-6.4 0a3.2 3.2 0 0 1 6.4 0zM9.1 10.9L16 4M13.2 6.8l2.3 2.3",
  box: "M3.5 4h13v5h-13zM3.5 11h13v5h-13zM6.2 6.5h.1M6.2 13.5h.1",
  activity: "M2.5 10.5H6L8.4 4l3.4 12 2.2-5.5h3.5",
  restart: "M16.5 10a6.5 6.5 0 1 1-2-4.7M16.5 2.5v4h-4",
  stop: "M5 5h10v10H5z",
  logs: "M4 5l4.5 5L4 15M10.5 15H16",
  back: "M12 4l-6 6 6 6",
  check: "M4 10.8l3.8 3.8L16 5.8",
  alert: "M10 4v7.5M10 15.8v.1",
  close: "M5 5l10 10M15 5L5 15",
};
