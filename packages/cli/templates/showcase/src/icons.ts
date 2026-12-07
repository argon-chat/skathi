// 24×24 stroke paths, drawn with `stroke="currentColor"` so an icon takes its colour from the text.
export const icons = {
  home: "M3 10.5 12 3l9 7.5V21h-6v-6H9v6H3z",
  window: "M3 5h18v14H3z M3 9h18 M6 7h.01",
  menu: "M3 4h18v16H3z M7 8h10 M7 12h6 M7 16h8",
  haptics: "M3 10v4 M7 7v10 M12 3v18 M17 7v10 M21 10v4",
  gamepad: "M7 6h10c2 0 3 1.6 3.5 4l1.2 6c.5 2.6-1.9 4-3.6 2.4L15 15H9l-3.1 3.4c-1.7 1.6-4.1.2-3.6-2.4l1.2-6C4 7.6 5 6 7 6z M5.5 10.5h5 M8 8v5 M15 11h.1 M18 9h.1",
  tray: "M6 17V10a6 6 0 0 1 12 0v7 M4 17h16 M10 21h4",
  files: "M6 2h8l5 5v15H6z M14 2v5h5 M9 13h6 M9 17h6",
  storage:
    "M4 6c0-1.7 3.6-3 8-3s8 1.3 8 3-3.6 3-8 3-8-1.3-8-3z M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6 M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3",
  network: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z M3 12h18 M12 3c5 5 5 13 0 18 M12 3c-5 5-5 13 0 18",
  media: "M3 5h18v14H3z M3 16l5-5 4 4 3-3 6 6 M16 9h.01",
  audio: "M9 18V5l12-2v13 M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0z M21 16a3 3 0 1 1-6 0 3 3 0 0 1 6 0z",
  graphics: "M12 3l9 16H3z M12 9v4",
  shaders:
    "M10 3l1.8 4.9L17 10l-5.2 2.1L10 17l-1.8-4.9L3 10l5.2-2.1z M18 14l.9 2.1L21 17l-2.1.9L18 20l-.9-2.1L15 17l2.1-.9z",
  motion: "M12 3v4 M12 17v4 M3 12h4 M17 12h4 M6 6l2.5 2.5 M15.5 15.5 18 18 M6 18l2.5-2.5 M15.5 8.5 18 6",
  styles:
    "M12 3a9 9 0 1 0 0 18c1.1 0 2-.9 2-2 0-.5-.2-1-.5-1.3-.3-.4-.5-.8-.5-1.3 0-1.1.9-2 2-2h2.4A4.6 4.6 0 0 0 21 9.8C21 6 17 3 12 3z M7.5 11h.01 M10 7h.01 M15 7.5h.01",
  layout: "M4 4h16v16H4z M4 10h16 M10 10v10",
  forms: "M4 7h16v10H4z M8 10v4 M17 4v3 M17 17v3",
  locale: "M4 5h9 M8.5 3v2 M6 5c1 3 3.5 5.5 6.5 6.5 M11 5c-1 3.5-3.5 6.5-7 8 M13 21l4-9 4 9 M14.5 18h5",
  permissions: "M12 3l8 3v6c0 4.5-3.4 8.3-8 9-4.6-.7-8-4.5-8-9V6z M9 12l2 2 4-4",
  system: "M4 5h16v11H4z M8 20h8 M12 16v4 M8 9l2 2-2 2 M13 13h3",
  workers: "M7 7h10v10H7z M10 3v4 M14 3v4 M10 17v4 M14 17v4 M3 10h4 M3 14h4 M17 10h4 M17 14h4",
} as const;

export type IconName = keyof typeof icons;
