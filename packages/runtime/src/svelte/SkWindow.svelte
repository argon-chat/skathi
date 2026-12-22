<script lang="ts">
  import { untrack } from "svelte";
  import { createAttachmentKey, type Attachment } from "svelte/attachments";
  import {
    createSkWindowPopout,
    registerWindowRoot,
    type SkWindowFocusOptions,
    type SkWindowTarget,
  } from "@skathi-native/runtime";
  import type { SkWindowProps } from "../svelte";

  let {
    title,
    bounds,
    chrome,
    backdrop,
    corner,
    shadow,
    alwaysOnTop,
    maxWidth,
    maxHeight,
    aspectRatio,
    opacity,
    visibleOnAllWorkspaces,
    trafficLightPosition,
    resizable,
    minWidth,
    minHeight,
    titleBarHeight,
    activate,
    visible,
    cover,
    taskbar,
    fullResolution,
    lowLatencySurface,
    ignoreMouseEvents,
    focusable,
    contentProtection,
    monitor,
    onopen,
    onclose,
    onerror,
    onfocus,
    onblur,
    onmaximize,
    onunmaximize,
    onminimize,
    onrestore,
    onresize,
    onmove,
    onshow,
    onhide,
    el = $bindable(null),
    windowId = $bindable(0),
    width = $bindable(0),
    height = $bindable(0),
    scale = $bindable(1),
    maximized: initiallyMaximized = false,
    minimized = $bindable(false),
    class: className,
    children,
    ...rest
  }: SkWindowProps = $props();

  let maximized = $state(false);
  export { maximized, minimized };
  const popout = createSkWindowPopout(
    () => ({
      title,
      bounds,
      chrome,
      backdrop,
      corner,
      shadow,
      alwaysOnTop,
      maxWidth,
      maxHeight,
      aspectRatio,
      opacity,
      visibleOnAllWorkspaces,
      trafficLightPosition,
      resizable,
      maximized: initiallyMaximized,
      minWidth,
      minHeight,
      titleBarHeight,
      activate,
      visible,
      cover,
      taskbar,
      fullResolution,
      lowLatencySurface,
      ignoreMouseEvents,
      focusable,
      contentProtection,
      monitor,
    }),
    {
      open: (id) => onopen?.(id),
      close: () => onclose?.(),
      error: (message) => onerror?.(message),
      focus: () => onfocus?.(),
      blur: () => onblur?.(),
      maximize: () => onmaximize?.(),
      unmaximize: () => onunmaximize?.(),
      minimize: () => onminimize?.(),
      restore: () => onrestore?.(),
      resize: (metrics) => onresize?.(metrics),
      move: (bounds) => onmove?.(bounds),
      show: (shown) => onshow?.(shown),
      hide: () => onhide?.(),
    },
    {
      get maximized() {
        return maximized;
      },
      set maximized(v) {
        maximized = v;
      },
      get minimized() {
        return minimized ?? false;
      },
      set minimized(v) {
        minimized = v;
      },
      get windowId() {
        return windowId ?? 0;
      },
      set windowId(v) {
        windowId = v;
      },
      get width() {
        return width ?? 0;
      },
      set width(v) {
        width = v;
      },
      get height() {
        return height ?? 0;
      },
      set height(v) {
        height = v;
      },
      get scale() {
        return scale ?? 1;
      },
      set scale(v) {
        scale = v;
      },
    },
  );

  export function mapFromMain(target: Element | null | undefined) {
    return popout.mapFromMain(target as SkWindowTarget | null | undefined);
  }

  export function focus(options?: SkWindowFocusOptions) {
    popout.focus(options);
  }

  export function minimize() {
    popout.minimize();
  }

  export function maximize() {
    popout.maximize();
  }

  export function unmaximize() {
    popout.unmaximize();
  }

  export function toggleMaximize() {
    popout.toggleMaximize();
  }

  export function restore() {
    popout.restore();
  }

  export function getBounds() {
    return popout.getBounds();
  }

  $effect(() => {
    popout.options();
    untrack(popout.sync);
  });

  // Spread rather than `{@attach}`: the attachment is then made before the children's effects, so they see their
  // window. Svelte detaches the root before the teardown but does not free it, so the close still reaches the host.
  const root: Attachment<HTMLElement> = (node) => {
    const target = node as unknown as SkWindowTarget;
    const unregister = registerWindowRoot(target);
    el = node;
    untrack(() => popout.open(target));
    return () => {
      popout.close();
      unregister();
    };
  };
  const rootAttachment = { [createAttachmentKey()]: root };
</script>

<div {...rest} {...rootAttachment} class={["sk-window-root", className]}>
  {@render children?.()}
</div>
