import type { ImageMetadata } from "astro";
import argonChat from "../assets/made-with/argon-chat.webp";
import framePlayer from "../assets/made-with/frame-player.webp";

// Made something with Skathi? Add it to the end of the list and open a pull request.
//
// The picture goes to docs/src/assets/made-with/: the app's window, about 2000px wide and 16:10. If
// you edit this file on GitHub, paste the picture into the pull request, and we add it for you.
// Show made-up data: no real names, messages or keys.

export interface MadeWith {
  name: string;
  /** What the app does, in a sentence or two. */
  text: string;
  /** Its website. The utm parameters are added for you. */
  url: string;
  /** The public repository, if there is one. */
  source?: string;
  platforms: readonly ("Windows" | "macOS" | "Linux")[];
  image: ImageMetadata;
  /** What the picture shows, for screen readers. */
  alt: string;
}

export const madeWith: readonly MadeWith[] = [
  {
    name: "Argon Chat",
    text: "Voice, chat and streams for your squad, with games you play together inside the call.",
    url: "https://argon.gl/",
    source: "https://github.com/argon-chat/client",
    platforms: ["Windows", "macOS", "Linux"],
    image: argonChat,
    alt: "Argon Chat: a space with text and voice channels on the left, a conversation in the middle and the members with their games on the right",
  },
  {
    name: "Frame Player 2",
    text: "A free, open-source video player on libmpv. Its glass controls blur the film right behind them.",
    url: "https://frameplayer.app/v2",
    source: "https://github.com/frameplayer/frame-player",
    platforms: ["Windows", "macOS"],
    image: framePlayer,
    alt: "Frame Player 2 playing a film about the night sky: a black hole fills the window, with a floating glass control bar and a preview of a chapter above the timeline",
  },
  {
    name: "Duta Mode POS",
    url: "",
    text: "A native point-of-sale app for a retail company's stores, built with Rust, Skathi and Vue. Scan items, apply discounts and take cash, QRIS or card payments. The sibling of our inventory app.",
    platforms: ["Windows"],
    image: "https://raw.githubusercontent.com/amrikasir/amrikasir.github.io/refs/heads/master/03-keranjang.png",
    alt: "Duta Mode POS checkout screen with three grocery items in the order list, a quantity and discount panel for the last scanned item, and a total of Rp 28.000 with cash, QRIS and card options",
  },
];

/** A link of the list, marked so that the app's own analytics can tell where a visit came from. */
export function campaignUrl(url: string): string {
  const marked = new URL(url);
  marked.searchParams.set("utm_source", "skathi.land");
  marked.searchParams.set("utm_medium", "referral");
  marked.searchParams.set("utm_campaign", "made-with-skathi");
  return marked.href;
}
