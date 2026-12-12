// The strokes of the settings window's own icons, on a 16x16 grid. They are drawn with the current
// colour and a round line (see SIcon.vue), so a tile, a button or a chevron only picks a name.

export const ICON_PATHS = {
  overview: [
    "M2.6 11.4a5.9 5.9 0 1 1 10.8 0",
    "M8 10.2l2.4-3.2",
    "M8 10.2h.01",
  ],
  general: [
    "M3 5h3.4M9.6 5H13M3 11h6.2M12.4 11H13",
    "M8 3.4a1.6 1.6 0 1 0 0 3.2 1.6 1.6 0 0 0 0-3.2z",
    "M10.8 9.4a1.6 1.6 0 1 0 0 3.2 1.6 1.6 0 0 0 0-3.2z",
  ],
  popup: [
    "M3.5 3.5h9a1 1 0 0 1 1 1v5.2a1 1 0 0 1-1 1H8.4L5.6 12.6V9.7H3.5a1 1 0 0 1-1-1V4.5a1 1 0 0 1 1-1z",
    "M5.4 6.2h5.2M5.4 8h3",
  ],
  away: ["M12.8 9.6A5.4 5.4 0 0 1 6.4 3.2a5.4 5.4 0 1 0 6.4 6.4z"],
  agents: [
    "M8 2.4l1.35 3.25L12.6 7l-3.25 1.35L8 11.6 6.65 8.35 3.4 7l3.25-1.35z",
    "M12.4 11v2.4M11.2 12.2h2.4",
  ],
  remote: ["M13.6 2.6L2.6 6.9l4.3 1.7 1.7 4.5z", "M6.9 8.6l3.6-3.2"],
  labs: [
    "M6.4 2.6h3.2M6.9 2.6v3.7L3.7 12a1.1 1.1 0 0 0 1 1.6h6.6a1.1 1.1 0 0 0 1-1.6L9.1 6.3V2.6",
    "M4.9 10.2h6.2",
  ],
  about: ["M8 2.5a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11z", "M8 7.4v3.3", "M8 5.3h.01"],
  search: ["M7 2.8a4.2 4.2 0 1 0 0 8.4 4.2 4.2 0 0 0 0-8.4z", "M10.2 10.2l3 3"],
  chevron: ["M6 3.5L10.5 8 6 12.5"],
  cloud: ["M4.5 12.6a3.4 3.4 0 0 1-.7-6.7 4.5 4.5 0 0 1 8.7.6 3.1 3.1 0 0 1-.6 6.1Z"],
  folder: ["M1.4 4.1A1.3 1.3 0 0 1 2.7 2.8H6l1.6 1.5h5.7A1.3 1.3 0 0 1 14.6 5.6v6.3a1.3 1.3 0 0 1-1.3 1.3H2.7a1.3 1.3 0 0 1-1.3-1.3ZM1.4 6.8h13.2"],
  close: ["M4 4l8 8M12 4l-8 8"],
  warn: ["M8 2.6L14 13H2z", "M8 6.5v3", "M8 11.3h.01"],
  check: ["M3.5 8.5l3 3 6-7"],
  play: ["M5.5 3.8v8.4L12.4 8z"],
} as const;

export type IconName = keyof typeof ICON_PATHS;
