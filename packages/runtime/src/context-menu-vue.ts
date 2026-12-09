import { defineComponent, h, mergeProps, onBeforeUnmount, ref, shallowRef, watch } from "@vue/runtime-core";
import type { PropType, VNodeRef } from "@vue/runtime-core";
import {
  bindSubmenu,
  createContextMenu,
  selectMenuItem,
  type SkMenuAim,
  type SkMenuCloseReason,
  type SkMenuBackdrop,
  type SkMenuPlacement,
  type WindowCorner,
} from "./context-menu";

const backdropProp = { type: String as PropType<SkMenuBackdrop>, default: undefined };
const appearanceProps = {
  backdrop: backdropProp,
  corner: { type: String as PropType<WindowCorner>, default: undefined },
  shadow: { type: Boolean, default: undefined },
};
const preventFocus = (event: MouseEvent) => event.preventDefault();

export const SkContextMenu = /*@__PURE__*/ defineComponent({
  name: "SkContextMenu",
  inheritAttrs: false,
  props: {
    ...appearanceProps,
    placement: String as PropType<SkMenuPlacement>,
    debugAim: Boolean,
    aim: String as PropType<SkMenuAim>,
  },
  emits: { close: (_reason: SkMenuCloseReason) => true },
  setup(props, { attrs, slots, expose, emit }) {
    const visible = ref(false);
    const context = shallowRef<unknown>();
    const menu = createContextMenu<unknown>(
      () => ({ backdrop: props.backdrop, corner: props.corner, shadow: props.shadow }),
      (open, value, reason) => {
        visible.value = open;
        context.value = value;
        if (!open && reason) emit("close", reason);
      },
      () => props.debugAim,
      () => props.placement,
      () => props.aim,
    );
    const attach: VNodeRef = (el) => menu.attach(el as HTMLElement | null);
    expose({ open: menu.open, close: menu.close });
    watch(() => [props.backdrop, props.corner, props.shadow], menu.refreshAppearance);
    onBeforeUnmount(menu.close);
    return () =>
      visible.value
        ? h(
            "div",
            mergeProps(attrs, {
              class: "sk-context-menu",
              "data-sk-menu-popup": "",
              role: "menu",
              ref: attach,
              onMousedown: preventFocus,
            }),
            slots.default?.({ context: context.value }),
          )
        : null;
  },
});

export const SkMenuItem = /*@__PURE__*/ defineComponent({
  name: "SkMenuItem",
  props: { disabled: Boolean },
  emits: ["select"],
  setup(props, { slots, emit }) {
    return () =>
      h(
        "div",
        {
          class: "sk-menu-item",
          role: "menuitem",
          "aria-disabled": String(props.disabled),
          onClick: (event: MouseEvent) => selectMenuItem(event, props.disabled, () => emit("select", event)),
        },
        slots.default?.(),
      );
  },
});

export const SkMenuSeparator = /*@__PURE__*/ defineComponent({
  name: "SkMenuSeparator",
  setup: () => () => h("div", { class: "sk-menu-separator", role: "separator" }),
});

export const SkSubmenu = /*@__PURE__*/ defineComponent({
  name: "SkSubmenu",
  inheritAttrs: false,
  props: { label: { type: String, required: true }, disabled: Boolean, ...appearanceProps },
  emits: { close: (_reason: SkMenuCloseReason) => true },
  setup(props, { slots, attrs, emit }) {
    const trigger = shallowRef<HTMLElement | null>(null);
    const visible = ref(false);
    const menu = createContextMenu(
      () => ({ backdrop: props.backdrop, corner: props.corner, shadow: props.shadow }),
      (open, _value, reason) => {
        visible.value = open;
        if (!open && reason) emit("close", reason);
      },
    );
    function open(keyboard: boolean) {
      if (trigger.value && !props.disabled) menu.openSubmenu(trigger.value, keyboard);
    }
    const attach: VNodeRef = (el) => menu.attach(el as HTMLElement | null);
    watch(
      trigger,
      (el, _, cleanup) => {
        if (el) cleanup(bindSubmenu(el, open));
      },
      { flush: "sync" },
    );
    watch(() => [props.backdrop, props.corner, props.shadow], menu.refreshAppearance);
    onBeforeUnmount(menu.close);
    return () => [
      h(
        "div",
        mergeProps(attrs, {
          ref: trigger,
          class: "sk-menu-item",
          role: "menuitem",
          "aria-haspopup": "menu",
          "aria-expanded": String(visible.value),
          "aria-disabled": String(props.disabled),
          onClick: () => open(false),
        }),
        [h("span", slots.label?.() ?? props.label), h("span", { class: "sk-menu-arrow", "aria-hidden": "true" })],
      ),
      visible.value
        ? h(
            "div",
            {
              class: "sk-context-menu",
              "data-sk-menu-popup": "",
              role: "menu",
              "aria-label": props.label,
              ref: attach,
              onMousedown: preventFocus,
            },
            slots.default?.(),
          )
        : null,
    ];
  },
});
