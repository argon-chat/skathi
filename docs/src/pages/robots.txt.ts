import type { APIRoute } from "astro";
import { isPreview } from "../lib/docs";

// A preview stays crawlable so that crawlers see its noindex; it has no sitemap to offer.
export const GET: APIRoute = ({ site }) =>
  new Response(
    isPreview(site)
      ? "User-agent: *\nAllow: /\n"
      : `User-agent: *\nAllow: /\n\nSitemap: ${new URL("/sitemap-index.xml", site)}\n`,
    { headers: { "Content-Type": "text/plain; charset=utf-8" } },
  );
