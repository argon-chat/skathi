import { getCollection, type CollectionEntry } from "astro:content";
import type { MarkdownHeading } from "astro";
import { expandCharts } from "../data/measurements";
import { defaultLocale, localeForPage, type LanguageLink, type Locale } from "../i18n";
import { checkMarkdown, checkPage } from "./check";
import type { IconName } from "./icons";
import { configMarkdown, configPage } from "./config";
import { catalogMarkdown, categoryId, workerText } from "./reference";
import { moduleOverview, workerSupport } from "./std";
import { references } from "./references";
import { isNew, newLabel } from "./release";
import { expandSamples } from "./samples";

export { isNew, newLabel, version } from "./release";

export const repository = "https://github.com/argon-chat/skathi";
export const docsHome = "/introduction/";

/** A build for preview.* (SITE_URL), which search engines must not index. */
export function isPreview(site: URL | undefined): boolean {
  return site?.hostname.startsWith("preview.") ?? false;
}

export const sections = [
  "Getting started",
  "Guides",
  "Elements",
  "Devtools",
  "Reference",
  "Contributing",
  "Embedding",
] as const;
export type Section = (typeof sections)[number];

/** The sidebar shows one tab at a time; `href` is where its switch leads. */
export const tabs = [
  {
    id: "apps",
    label: "Apps",
    icon: "grid",
    href: docsHome,
    sections: ["Getting started", "Guides", "Elements", "Devtools"],
  },
  { id: "reference", label: "Reference", icon: "layers", href: "/css/", sections: ["Reference", "Contributing"] },
  { id: "embedding", label: "Embedding", icon: "package", href: "/embedding/overview/", sections: ["Embedding"] },
] as const satisfies readonly {
  id: string;
  label: string;
  icon: IconName;
  href: string;
  sections: readonly Section[];
}[];
export type Tab = (typeof tabs)[number];

export interface SectionGroup {
  name: string;
  icon: IconName;
}

/** Subheadings inside a section, in order; a page names one with `group`, and ungrouped pages come first. */
export const sectionGroups: Partial<Record<Section, readonly SectionGroup[]>> = {
  Guides: [
    { name: "Recipes", icon: "book-open" },
    { name: "Windows", icon: "window" },
    { name: "Rendering and effects", icon: "sparkle" },
    { name: "Input and media", icon: "pen" },
    { name: "Performance", icon: "gauge" },
    { name: "Frameworks", icon: "braces" },
    { name: "Testing and shipping", icon: "check-circle" },
  ],
  Elements: [
    { name: "Skathi elements", icon: "wand" },
    { name: "Components", icon: "component" },
    { name: "HTML elements", icon: "code" },
  ],
};

export function sectionGroup(section: Section, name: string): SectionGroup | undefined {
  return sectionGroups[section]?.find((group) => group.name === name);
}

export function tabOf(section: Section | undefined): Tab {
  return tabs.find((tab) => (tab.sections as readonly Section[]).includes(section ?? "Getting started")) ?? tabs[0];
}

function groupIndex(page: CollectionEntry<"docs">): number {
  const { section, group } = page.data;
  if (group === undefined) return -1;
  const index = sectionGroups[section]?.findIndex((entry) => entry.name === group) ?? -1;
  if (index < 0) throw new Error(`${page.id}: "${group}" is not a group of ${section}; see sectionGroups.`);
  return index;
}

/** The IoT landing is not public yet: `astro dev` serves it, a build leaves it and its links out. */
export const iotLanding = import.meta.env.DEV;

/** A heading in the page's table of contents; `fresh` when its section arrived in the current release. */
export interface TocHeading extends MarkdownHeading {
  fresh?: boolean;
}

export type PageStatus = NonNullable<CollectionEntry<"docs">["data"]["status"]>;

export const statusLabels: Record<PageStatus, string> = { experimental: "Experimental" };

export function pageUrl(id: string): string {
  return `/${id}/`;
}

export function markdownUrl(id: string): string {
  return `/${id}.md`;
}

type Doc = CollectionEntry<"docs">;

export function pageLanguages(page: Doc, pages: Doc[]): LanguageLink[] {
  const source = page.data.source ?? page.id;
  return pages
    .filter((entry) => (entry.data.source ?? entry.id) === source)
    .map(({ id }) => {
      const { name, lang, ogLocale } = localeForPage(id);
      return { name, lang, ogLocale, path: pageUrl(id) };
    })
    .sort((a, b) => Number(b.lang === defaultLocale.lang) - Number(a.lang === defaultLocale.lang));
}

export async function guideLinks(locale: Locale) {
  const pages = await getCollection("docs", ({ id }) => localeForPage(id).lang === locale.lang);
  const translated = (source: string) => pages.find((page) => page.data.source === source)?.id ?? source;
  const example = pages.find((page) => page.data.featured);
  return {
    quickStart: pageUrl(translated("quick-start")),
    comparison: pageUrl(translated("comparison")),
    example: example && { href: pageUrl(example.id), label: example.data.label ?? example.data.title },
  };
}

export async function getDocs(): Promise<CollectionEntry<"docs">[]> {
  return (await getCollection("docs")).sort(
    (a, b) =>
      sections.indexOf(a.data.section) - sections.indexOf(b.data.section) ||
      groupIndex(a) - groupIndex(b) ||
      a.data.order - b.data.order ||
      a.data.title.localeCompare(b.data.title),
  );
}

export function pageMarkdown(page: CollectionEntry<"docs">, site: URL): string {
  const locale = localeForPage(page.id);
  const text = (page.body ?? "").replace(/^#\s+[^\n]*(?:\r?\n|$)/, "").trim();
  let body = expandCharts(expandSamples(text, locale === defaultLocale ? undefined : site), locale.lang).trim();
  if (page.id === "std") {
    body = body.replace("<StdModules />", () =>
      [
        "| Module | What it gives | In a worker |",
        "| --- | --- | --- |",
        ...moduleOverview.map(([name, summary]) => {
          const worker = workerSupport(name);
          const cell = worker ? workerText(worker) : "No";
          return `| [\`${name}\`](#${categoryId(name)}) | ${summary.replaceAll("|", "\\|")} | ${cell} |`;
        }),
      ].join("\n"),
    );
  }
  const reference = references[page.id];
  const catalog = reference
    ? `\n\n${catalogMarkdown(reference, site)}`
    : page.id === configPage.id
      ? `\n\n${configMarkdown(site)}`
      : page.id === checkPage.id
        ? `\n\n${checkMarkdown(site)}`
        : "";
  const status = page.data.status ? `\n\nStatus: ${statusLabels[page.data.status]}` : "";
  const fresh = isNew(page.data.since) ? `\n\n${newLabel}` : "";
  return `# ${page.data.title}\n\n> ${page.data.description}\n\n${locale.copy.article.source} ${new URL(pageUrl(page.id), site).href}${status}${fresh}\n\n${body}${catalog}\n`;
}
