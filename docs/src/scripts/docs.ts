import { navigate, type TransitionBeforeSwapEvent } from "astro:transitions/client";
import defaultControls from "../i18n/en/controls";

let initializedBody: HTMLElement | undefined;
let pageEvents: AbortController | undefined;

function initializePage(): void {
  if (initializedBody === document.body) return;
  initializedBody = document.body;
  pageEvents?.abort();
  pageEvents = new AbortController();
  const { signal } = pageEvents;
  const root = document.documentElement;
  const media = window.matchMedia("(prefers-color-scheme: dark)");
  let preference = "system";
  try {
    preference = localStorage.getItem("skathi-theme") ?? "system";
  } catch {}

  function setTheme(value: string): void {
    preference = value;
    const theme = value === "system" ? (media.matches ? "dark" : "light") : value;
    root.dataset["theme"] = theme;
    document
      .querySelector('meta[name="theme-color"]')
      ?.setAttribute("content", theme === "dark" ? "#17161e" : "#faf9f6");
    document.querySelectorAll<HTMLButtonElement>("[data-theme-choice]").forEach((button) => {
      button.setAttribute("aria-pressed", String(button.dataset["themeChoice"] === value));
    });
  }

  setTheme(preference);
  document.querySelectorAll<HTMLButtonElement>("[data-theme-choice]").forEach((button) => {
    button.addEventListener(
      "click",
      () => {
        const choice = button.dataset["themeChoice"] ?? "system";
        setTheme(choice);
        try {
          localStorage.setItem("skathi-theme", choice);
        } catch {}
      },
      { signal },
    );
  });
  media.addEventListener(
    "change",
    () => {
      if (preference === "system") setTheme("system");
    },
    { signal },
  );

  const menu = document.getElementById("menu-toggle");
  const backdrop = document.getElementById("nav-backdrop");
  const shell = document.querySelector<HTMLElement>(".docs-shell");
  function closeNav(): void {
    const wasOpen = root.classList.contains("nav-open");
    root.classList.remove("nav-open");
    menu?.setAttribute("aria-expanded", "false");
    menu?.setAttribute("aria-label", "Open navigation");
    if (backdrop) backdrop.hidden = true;
    if (shell) shell.inert = false;
    if (wasOpen) menu?.focus();
  }
  menu?.addEventListener(
    "click",
    () => {
      if (root.classList.contains("nav-open")) {
        closeNav();
        return;
      }
      root.classList.add("nav-open");
      menu.setAttribute("aria-expanded", "true");
      menu.setAttribute("aria-label", "Close navigation");
      if (backdrop) backdrop.hidden = false;
      if (shell) shell.inert = true;
    },
    { signal },
  );
  backdrop?.addEventListener("click", closeNav, { signal });
  window.addEventListener(
    "keydown",
    (event) => {
      if (event.key === "Escape") closeNav();
      if (event.key !== "Tab" || !root.classList.contains("nav-open")) return;
      const controls = [
        ...document.querySelectorAll<HTMLElement>(
          ".mobile-header button, .sidebar a, .sidebar button, .sidebar summary",
        ),
      ].filter((element) => element.getClientRects().length > 0);
      const first = controls[0];
      const last = controls.at(-1);
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last?.focus();
      }
      if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first?.focus();
      }
    },
    { signal },
  );
  window.matchMedia("(width > 700px)").addEventListener(
    "change",
    (event) => {
      if (event.matches) closeNav();
    },
    { signal },
  );
  const collapse = document.getElementById("nav-collapse");
  const expand = document.getElementById("nav-expand");
  function setCollapsed(collapsed: boolean): void {
    if (collapsed) root.dataset["nav"] = "collapsed";
    else delete root.dataset["nav"];
    collapse?.setAttribute("aria-expanded", String(!collapsed));
    expand?.setAttribute("aria-expanded", String(!collapsed));
    try {
      localStorage.setItem("skathi-nav", collapsed ? "collapsed" : "open");
    } catch {}
    (collapsed ? expand : collapse)?.focus();
  }
  if (root.dataset["nav"] === "collapsed") {
    collapse?.setAttribute("aria-expanded", "false");
    expand?.setAttribute("aria-expanded", "false");
  }
  collapse?.addEventListener("click", () => setCollapsed(true), { signal });
  expand?.addEventListener("click", () => setCollapsed(false), { signal });

  const tabBar = document.querySelector<HTMLElement>(".nav-tabs");
  if (tabBar) {
    const current = () => tabBar.querySelector<HTMLAnchorElement>("a[aria-current]");
    const select = (link: HTMLAnchorElement) => {
      current()?.removeAttribute("aria-current");
      link.setAttribute("aria-current", "true");
    };
    const pillTo = (x: number, width: number) => {
      tabBar.style.setProperty("--pill-x", `${x}px`);
      tabBar.style.setProperty("--pill-w", `${width}px`);
    };
    // Runs `fn` with transitions off, so layout read inside it is where things settle.
    const settled = <T>(fn: () => T): T => {
      tabBar.classList.add("is-measuring");
      const result = fn();
      void tabBar.offsetWidth;
      tabBar.classList.remove("is-measuring");
      return result;
    };
    const place = () => {
      const link = current();
      if (link) settled(() => pillTo(link.offsetLeft, link.offsetWidth));
    };
    place();
    tabBar.classList.add("has-pill");
    const resize = new ResizeObserver(place);
    resize.observe(tabBar);
    signal.addEventListener("abort", () => resize.disconnect());
    tabBar.addEventListener(
      "click",
      (event) => {
        const link = event.target instanceof Element ? event.target.closest("a") : null;
        const from = current();
        if (!link || !from || link === from || event.button !== 0) return;
        if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        // The label opening moves the link while the pill travels, so the pill aims at where the link settles.
        const target = settled(() => {
          select(link);
          const rect = { x: link.offsetLeft, width: link.offsetWidth };
          select(from);
          return rect;
        });
        select(link);
        pillTo(target.x, target.width);
        const reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
        window.setTimeout(() => void navigate(link.href), reduce ? 0 : 240);
      },
      { signal },
    );
  }

  document
    .getElementById("mobile-search")
    ?.addEventListener("click", () => window.dispatchEvent(new Event("skathi:search")), { signal });

  const tocLinks = [...document.querySelectorAll<HTMLAnchorElement>("[data-toc-id]")];
  const allTocLinks = [...document.querySelectorAll<HTMLAnchorElement>(".toc-link")];
  const toc = document.querySelector<HTMLElement>(".toc");
  // Looked up on every update: the catalog island re-renders its group headings when filters change.
  const headingElements = () =>
    tocLinks
      .map((link) => document.getElementById(link.dataset["tocId"] ?? ""))
      .filter((heading): heading is HTMLElement => heading !== null && heading.getClientRects().length > 0);

  const prose = document.querySelector<HTMLElement>(".prose");
  const controls = { ...defaultControls, ...prose?.dataset };
  document.querySelectorAll<HTMLHeadingElement>(".prose h2[id], .prose h3[id]").forEach((heading) => {
    if (heading.querySelector(".heading-anchor")) return;
    const anchor = document.createElement("a");
    anchor.className = "heading-anchor";
    anchor.href = `#${heading.id}`;
    anchor.setAttribute("aria-label", controls.link.replace("{title}", heading.textContent ?? ""));
    anchor.innerHTML =
      '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="M10 14a4.5 4.5 0 0 0 6.4 0l3.2-3.2a4.5 4.5 0 0 0-6.4-6.4L12 5.6M14 10a4.5 4.5 0 0 0-6.4 0l-3.2 3.2a4.5 4.5 0 0 0 6.4 6.4l1.2-1.2"/></svg>';
    heading.append(anchor);
  });

  prose
    ?.querySelectorAll<HTMLElement>(".wide, :scope > blockquote, :scope > .callout, :scope > .migration")
    .forEach((block) => (block.dataset["railBend"] = ""));
  const rail = prose ? document.createElement("div") : undefined;
  const svgNS = "http://www.w3.org/2000/svg";
  const railSvg = document.createElementNS(svgNS, "svg");
  const railTrack = document.createElementNS(svgNS, "path");
  const railFill = document.createElementNS(svgNS, "path");
  const railGradient = document.createElementNS(svgNS, "linearGradient");
  let railNodes: { node: HTMLElement; heading: HTMLElement; top: number }[] = [];
  let railTop = 0;
  let railHeight = 0;
  let railLength = 0;
  const lineX = 4.5;
  function railPath(): string {
    if (!rail) return "";
    const box = rail.getBoundingClientRect();
    const bend = 32;
    const clearance = 16;
    let y = 0;
    let d = `M${lineX} 0`;
    const frames = [...document.querySelectorAll<HTMLElement>(".prose [data-rail-bend]")]
      .map((frame) => frame.getBoundingClientRect())
      .filter((r) => r.height > 0 && r.left < box.left + lineX + clearance)
      .map((r) => ({ top: r.top - box.top, bottom: r.bottom - box.top, x: r.left - box.left - clearance }))
      .sort((a, b) => a.top - b.top);
    for (const frame of frames) {
      const start = frame.top - clearance - bend;
      const end = frame.bottom + clearance + bend;
      if (start < y || end > railHeight) continue;
      const mid = bend / 2;
      d += ` V${start} C${lineX} ${start + mid} ${frame.x} ${start + mid} ${frame.x} ${start + bend}`;
      d += ` V${end - bend} C${frame.x} ${end - mid} ${lineX} ${end - mid} ${lineX} ${end}`;
      y = end;
    }
    return `${d} V${railHeight}`;
  }
  function lengthAtDepth(depth: number): number {
    let low = 0;
    let high = railLength;
    for (let i = 0; i < 18; i++) {
      const mid = (low + high) / 2;
      if (railTrack.getPointAtLength(mid).y < depth) low = mid;
      else high = mid;
    }
    return high;
  }
  function layoutRail(): void {
    if (!prose || !rail) return;
    const sections = [...prose.querySelectorAll<HTMLElement>(":scope h2")].filter(
      (heading) => heading.getClientRects().length > 0,
    );
    rail.hidden = sections.length < 2;
    if (rail.hidden) return;
    const origin = prose.getBoundingClientRect().top;
    const first = sections[0];
    railTop = first ? first.getBoundingClientRect().top - origin + 18 : 0;
    railHeight = Math.max(0, prose.getBoundingClientRect().height - railTop - 8);
    rail.style.setProperty("--rail-top", `${railTop}px`);
    rail.style.setProperty("--rail-height", `${railHeight}px`);
    const d = railPath();
    railTrack.setAttribute("d", d);
    railFill.setAttribute("d", d);
    railLength = railTrack.getTotalLength();
    rail.style.setProperty("--rail-length", `${railLength}`);
    railFill.style.strokeDasharray = `${railLength} ${railLength}`;
    railNodes.forEach(({ node }) => node.remove());
    railNodes = sections.map((heading) => {
      const node = document.createElement("span");
      node.className = "rail-node";
      const top = heading.getBoundingClientRect().top - origin + 18;
      node.style.top = `${top - railTop}px`;
      rail.append(node);
      return { node, heading, top };
    });
    updateReading();
  }
  if (prose && rail) {
    rail.className = "rail";
    rail.setAttribute("aria-hidden", "true");
    railGradient.id = "rail-gradient";
    railGradient.setAttribute("gradientUnits", "userSpaceOnUse");
    railGradient.setAttribute("x1", "0");
    railGradient.setAttribute("x2", "0");
    for (const name of ["from", "to"]) {
      const stop = document.createElementNS(svgNS, "stop");
      stop.setAttribute("class", `rail-stop-${name}`);
      stop.setAttribute("offset", name === "from" ? "0" : "1");
      railGradient.append(stop);
    }
    const defs = document.createElementNS(svgNS, "defs");
    defs.append(railGradient);
    railTrack.setAttribute("class", "rail-track");
    railFill.setAttribute("class", "rail-fill");
    railSvg.append(defs, railTrack, railFill);
    rail.append(railSvg);
    prose.prepend(rail);
    prose.classList.add("has-rail");
    new ResizeObserver(() => layoutRail()).observe(prose);
  }

  let ticking = false;
  function updateReading(): void {
    // Over the last screen of scroll the reading line slides to the viewport's bottom, so the
    // sections that never reach 32% are still read by the end of the page.
    const base = window.innerHeight * 0.32;
    const maxScroll = document.documentElement.scrollHeight - window.innerHeight;
    const zone = Math.min(window.innerHeight, maxScroll);
    const approach = zone > 0 ? Math.min(Math.max(1 - (maxScroll - window.scrollY) / zone, 0), 1) : 0;
    const line = base + approach * (window.innerHeight - base);
    if (prose && rail && !rail.hidden) {
      const reading = line - prose.getBoundingClientRect().top;
      const filled = Math.min(Math.max(reading - railTop, 0), railHeight);
      const length = filled <= 0 ? 0 : filled >= railHeight ? railLength : lengthAtDepth(filled);
      railFill.style.strokeDashoffset = `${railLength - length}`;
      railGradient.setAttribute("y1", "0");
      railGradient.setAttribute("y2", `${Math.max(filled, 1)}`);
      railNodes.forEach(({ node, heading, top }) => {
        const passed = reading >= top;
        node.classList.toggle("is-passed", passed);
        heading.classList.toggle("is-reached", passed);
      });
    }
    const active = headingElements()
      .filter((heading) => heading.getBoundingClientRect().top <= line)
      .at(-1);
    let selectedLink: HTMLAnchorElement | undefined;
    allTocLinks.forEach((link) => {
      const selected = active ? link.dataset["tocId"] === active.id : link.hasAttribute("data-toc-overview");
      link.classList.toggle("is-active", selected);
      if (selected) {
        link.setAttribute("aria-current", "location");
        selectedLink = link;
      } else link.removeAttribute("aria-current");
    });
    if (toc && selectedLink) {
      toc.style.setProperty("--toc-y", `${selectedLink.offsetTop}px`);
      toc.style.setProperty("--toc-h", `${selectedLink.offsetHeight}px`);
      toc.classList.add("has-marker");
    }
    ticking = false;
  }
  window.addEventListener(
    "scroll",
    () => {
      if (!ticking) {
        ticking = true;
        window.requestAnimationFrame(updateReading);
      }
    },
    { passive: true, signal },
  );
  window.addEventListener("resize", layoutRail, { passive: true, signal });
  document.fonts?.ready.then(layoutRail);
  layoutRail();
  updateReading();

  function attachCopy(button: HTMLButtonElement, code: () => HTMLElement | null | undefined): void {
    const label = button.querySelector<HTMLElement>(".code-copy-label");
    const status = document.createElement("span");
    status.className = "sr-only";
    status.setAttribute("role", "status");
    button.after(status);
    let reset: number | undefined;
    button.addEventListener(
      "click",
      async () => {
        const target = code();
        if (!target) return;
        window.clearTimeout(reset);
        try {
          await navigator.clipboard.writeText(target.textContent ?? "");
          button.dataset["state"] = "copied";
          if (label) label.textContent = controls.copied;
          status.textContent = controls.success;
        } catch {
          if (label) label.textContent = controls.select;
          const range = document.createRange();
          range.selectNodeContents(target);
          const selection = window.getSelection();
          selection?.removeAllRanges();
          selection?.addRange(range);
          status.textContent = controls.failure;
        }
        reset = window.setTimeout(() => {
          delete button.dataset["state"];
          if (label) label.textContent = controls.copy;
          status.textContent = "";
        }, 2200);
      },
      { signal },
    );
  }

  // Fences marked os="…" or framework="…" are variants: consecutive ones of one kind share a block with
  // a tab each, and the choice is the site-wide one (data-os / data-framework on the root).
  const tabKinds = {
    os: { label: controls.os, names: { windows: "Windows", unix: "macOS / Linux" } },
    framework: { label: controls.framework, names: { vue: "Vue", svelte: "Svelte" } },
  } as const;
  type TabKind = keyof typeof tabKinds;
  document.querySelectorAll<HTMLPreElement>(".prose pre").forEach((pre) => {
    const code = pre.querySelector("code");
    if (!code || pre.closest("[data-code-block]")) return;
    const titleText = pre.dataset["title"] ?? pre.dataset["language"] ?? code.dataset["language"] ?? "Code";
    const kind: TabKind | undefined = pre.dataset["os"] ? "os" : pre.dataset["framework"] ? "framework" : undefined;
    const variant = kind && pre.dataset[kind];
    const group = pre.previousElementSibling;
    if (kind && variant && group instanceof HTMLElement && group.dataset["tabGroup"] === kind) {
      const label = Object.assign(document.createElement("span"), { textContent: titleText });
      label.dataset[kind] = variant;
      group.querySelector(".code-title")?.append(label);
      group.querySelector(".code-tabs")?.append(variantTab(kind, variant));
      group.append(pre);
      return;
    }
    const wrapper = document.createElement("div");
    wrapper.className = "code-block";
    pre.before(wrapper);
    const toolbar = document.createElement("div");
    toolbar.className = "code-toolbar";
    const title = document.createElement("span");
    title.className = "code-title";
    const button = document.createElement("button");
    button.type = "button";
    button.className = "code-copy";
    button.setAttribute("aria-label", controls.snippet);
    button.innerHTML =
      '<svg class="code-copy-icon" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path class="icon-copy" d="M9 9h11v11H9V9Zm-4 6H4V4h11v1"/><path class="icon-check" d="m5 12 5 5L20 7"/></svg>';
    button.append(
      Object.assign(document.createElement("span"), { className: "code-copy-label", textContent: controls.copy }),
    );
    if (kind && variant) {
      wrapper.dataset["tabGroup"] = kind;
      const label = document.createElement("span");
      label.dataset[kind] = variant;
      label.textContent = titleText;
      title.append(label);
      const tabs = document.createElement("div");
      tabs.className = "code-tabs";
      tabs.setAttribute("role", "group");
      tabs.setAttribute("aria-label", tabKinds[kind].label);
      tabs.append(variantTab(kind, variant));
      const actions = document.createElement("div");
      actions.className = "code-actions";
      actions.append(tabs, button);
      toolbar.append(title, actions);
    } else {
      title.textContent = titleText;
      toolbar.append(title, button);
    }
    wrapper.append(toolbar, pre);
    attachCopy(button, () =>
      kind ? [...wrapper.querySelectorAll<HTMLElement>("pre > code")].find((c) => c.offsetParent !== null) : code,
    );
  });
  function variantTab(kind: TabKind, variant: string): HTMLButtonElement {
    const tab = document.createElement("button");
    tab.type = "button";
    tab.dataset[`${kind}Choice`] = variant;
    tab.setAttribute("aria-pressed", "false");
    const names: Record<string, string> = tabKinds[kind].names;
    tab.textContent = names[variant] ?? variant;
    return tab;
  }

  document.querySelectorAll<HTMLElement>("[data-code-block]").forEach((block) => {
    const button = block.querySelector<HTMLButtonElement>(".code-copy");
    if (button)
      attachCopy(button, () =>
        [...block.querySelectorAll<HTMLElement>(".code-variant code")].find((code) => code.offsetParent !== null),
      );
  });

  const frameworkButtons = [...document.querySelectorAll<HTMLButtonElement>("[data-framework-choice]")];
  function setFramework(value: string): void {
    root.dataset["framework"] = value;
    frameworkButtons.forEach((button) =>
      button.setAttribute("aria-pressed", String(button.dataset["frameworkChoice"] === value)),
    );
  }
  setFramework(root.dataset["framework"] === "svelte" ? "svelte" : "vue");
  frameworkButtons.forEach((button) =>
    button.addEventListener(
      "click",
      () => {
        const value = button.dataset["frameworkChoice"];
        if (!value) return;
        const before = button.getBoundingClientRect().top;
        setFramework(value);
        window.scrollBy({ top: button.getBoundingClientRect().top - before, behavior: "instant" });
        try {
          localStorage.setItem("skathi-framework", value);
        } catch {}
      },
      { signal },
    ),
  );

  const osButtons = [...document.querySelectorAll<HTMLButtonElement>("[data-os-choice]")];
  function setOs(value: string): void {
    root.dataset["os"] = value;
    osButtons.forEach((button) => button.setAttribute("aria-pressed", String(button.dataset["osChoice"] === value)));
  }
  setOs(root.dataset["os"] === "unix" ? "unix" : "windows");
  osButtons.forEach((button) =>
    button.addEventListener(
      "click",
      () => {
        const value = button.dataset["osChoice"];
        if (!value) return;
        setOs(value);
        try {
          localStorage.setItem("skathi-os", value);
        } catch {}
      },
      { signal },
    ),
  );

  const { copySuccess = "Copied!", copyFailure = "Press Ctrl C" } = document.body.dataset;
  document.querySelectorAll<HTMLButtonElement>("button[data-copy]").forEach((button) => {
    const label = button.querySelector<HTMLElement>("[data-copy-label]");
    const original = label?.textContent ?? "";
    button.addEventListener(
      "click",
      async () => {
        try {
          await navigator.clipboard.writeText(button.dataset["copy"] ?? "");
          if (label) label.textContent = copySuccess;
        } catch {
          if (label) label.textContent = copyFailure;
        }
        window.setTimeout(() => {
          if (label) label.textContent = original;
        }, 2000);
      },
      { signal },
    );
  });

  document.querySelectorAll<HTMLQuoteElement>(".prose blockquote:not([data-kind])").forEach((quote) => {
    const lead = quote.querySelector(":scope > p:first-child > strong:first-child")?.textContent?.replace(/:$/, "");
    const kind = lead?.toLowerCase();
    quote.classList.add("callout");
    if (kind === "warning" || kind === "caution" || kind === "important") quote.dataset["kind"] = "warning";
    else if (kind === "tip") quote.dataset["kind"] = "tip";
    else quote.dataset["kind"] = "note";
  });

  document.querySelectorAll<HTMLTableElement>(".prose table:not([data-plain])").forEach((table) => {
    const wrapper = document.createElement("div");
    wrapper.className = "table-scroll";
    wrapper.tabIndex = 0;
    wrapper.setAttribute("role", "region");
    wrapper.setAttribute("aria-label", controls.table);
    table.before(wrapper);
    wrapper.append(table);
  });

  const demos = [...document.querySelectorAll<HTMLVideoElement>("video[data-demo]")];
  if (demos.length) {
    const attach = (video: HTMLVideoElement): void => {
      const pending = video.querySelectorAll<HTMLSourceElement>("source[data-src]");
      if (!pending.length) return;
      for (const source of pending) {
        source.src = source.dataset["src"] ?? "";
        source.removeAttribute("data-src");
      }
      video.load();
    };
    const still =
      window.matchMedia("(prefers-reduced-motion: reduce)").matches ||
      (navigator as Navigator & { connection?: { saveData?: boolean } }).connection?.saveData === true;
    if (still)
      for (const video of demos) {
        attach(video);
        video.controls = true;
      }
    else {
      const watcher = new IntersectionObserver(
        (entries) => {
          for (const entry of entries) {
            const video = entry.target as HTMLVideoElement;
            if (entry.isIntersecting) {
              attach(video);
              void video.play().catch(() => {});
            } else video.pause();
          }
        },
        { rootMargin: "200px 0px" },
      );
      for (const video of demos) watcher.observe(video);
      signal.addEventListener("abort", () => watcher.disconnect());
    }
  }
}

/** Keeps the nav where it was across a navigation, then glides the current page into view if it is off screen. */
function revealCurrentPage(previousScroll?: number): void {
  const nav = document.querySelector<HTMLElement>(".sidebar-nav");
  const current = nav?.querySelector<HTMLElement>("a[aria-current]");
  if (!nav) return;
  if (previousScroll !== undefined) nav.scrollTop = previousScroll;
  if (!current) return;
  const section = current.closest("details");
  if (section) section.open = true;
  const area = nav.getBoundingClientRect();
  const link = current.getBoundingClientRect();
  const margin = 24;
  const above = link.top < area.top + margin;
  if (!above && link.bottom <= area.bottom - margin) return;
  const top =
    previousScroll === undefined
      ? nav.scrollTop + link.top - area.top - (area.height - link.height) / 2
      : above
        ? nav.scrollTop + link.top - area.top - margin
        : nav.scrollTop + link.bottom - area.bottom + margin;
  const instant = previousScroll === undefined || window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  nav.scrollTo({ top, behavior: instant ? "instant" : "smooth" });
}

let navScroll: number | undefined;
document.addEventListener("astro:before-swap", (event: TransitionBeforeSwapEvent) => {
  event.newDocument.documentElement.dataset["theme"] = document.documentElement.dataset["theme"] ?? "dark";
  const collapsed = document.documentElement.dataset["nav"];
  if (collapsed) event.newDocument.documentElement.dataset["nav"] = collapsed;
  const tabOf = (doc: Document) => doc.querySelector<HTMLElement>(".nav-tabs")?.dataset["tab"];
  navScroll =
    tabOf(document) === tabOf(event.newDocument) ? document.querySelector(".sidebar-nav")?.scrollTop : undefined;
  event.newDocument.querySelectorAll<HTMLDetailsElement>(".sidebar-nav details[data-section]").forEach((d) => {
    const open = sectionChoices.get(d.dataset["section"] ?? "");
    if (open !== undefined && !d.querySelector("a[aria-current]")) d.open = open;
  });
});
// Sections the reader opened or closed by hand; the rest follow the page, with only its own section open.
const sectionChoices = new Map<string, boolean>();
document.addEventListener("click", (event) => {
  const summary = event.target instanceof Element ? event.target.closest(".sidebar-nav summary") : null;
  const details = summary?.parentElement;
  if (!(details instanceof HTMLDetailsElement)) return;
  event.preventDefault();
  const open = !details.open || details.dataset["closing"] !== undefined;
  if (details.dataset["section"]) sectionChoices.set(details.dataset["section"], open);
  toggleSection(details, open);
});
// A double click on a section heading would select the links below it.
document.addEventListener("mousedown", (event) => {
  if (event.detail > 1 && event.target instanceof Element && event.target.closest(".sidebar-nav summary"))
    event.preventDefault();
});

// <details> opens and closes in one frame; the list's height is animated instead, and `open` drops after it.
function toggleSection(details: HTMLDetailsElement, open: boolean): void {
  const list = details.querySelector<HTMLElement>(":scope > ul");
  list?.getAnimations().forEach((animation) => animation.cancel());
  delete details.dataset["closing"];
  if (!list || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    details.open = open;
    return;
  }
  details.open = true;
  const height = `${list.offsetHeight}px`;
  const frames = [
    { height: "0px", opacity: 0 },
    { height, opacity: 1 },
  ];
  if (!open) details.dataset["closing"] = "";
  const animation = list.animate(open ? frames : frames.reverse(), {
    duration: open ? 240 : 180,
    easing: "cubic-bezier(0.16, 1, 0.3, 1)",
  });
  list.style.overflow = "clip";
  animation.oncancel = () => (list.style.overflow = "");
  animation.onfinish = () => {
    list.style.overflow = "";
    if (open) return;
    details.open = false;
    delete details.dataset["closing"];
  };
}
document.addEventListener("astro:after-swap", () => revealCurrentPage(navScroll));
document.addEventListener("astro:page-load", initializePage);
initializePage();
revealCurrentPage();
