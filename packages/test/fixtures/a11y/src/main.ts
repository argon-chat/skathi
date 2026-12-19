import { createApp, h, nextTick, ref, Teleport } from "@skathi-native/runtime";

const checked = ref(true);
const tab = ref<"account" | "password">("account");
const dialogOpen = ref(false);
const confirm = ref<HTMLElement | null>(null);

const button = (label: string, extra: Record<string, unknown> = {}) =>
  h("button", { style: { padding: "6px 12px", border: "1px solid #999", borderRadius: "6px" }, ...extra }, label);

const tabTrigger = (value: "account" | "password", label: string) =>
  h(
    "button",
    {
      id: `tab-${value}`,
      role: "tab",
      "aria-selected": String(tab.value === value),
      "aria-controls": `panel-${value}`,
      onClick: () => (tab.value = value),
      style: { padding: "4px 10px", background: tab.value === value ? "#fff" : "transparent" },
    },
    label,
  );

function openDialog() {
  dialogOpen.value = true;
  nextTick(() => confirm.value?.focus());
}

function onKey(e: KeyboardEvent) {
  if (e.key === "Escape" && dialogOpen.value) dialogOpen.value = false;
}
window.addEventListener("keydown", onKey);

const App = {
  render: () =>
    h("main", { style: { display: "flex", flexDirection: "column", gap: "16px", padding: "20px" } }, [
      h(
        "section",
        { style: { display: "flex", gap: "8px" } },
        ["Default", "Secondary", "Destructive", "Outline", "Ghost", "Link"]
          .map((label) => button(label))
          .concat(button("Disabled", { disabled: true })),
      ),
      h("section", { style: { display: "flex", gap: "8px", alignItems: "center" } }, [
        h("label", { for: "name" }, "Name"),
        h("input", { id: "name", value: "A native gpui text input", style: { width: "260px" } }),
      ]),
      h("div", {
        role: "progressbar",
        "aria-valuemin": 0,
        "aria-valuemax": 100,
        "aria-valuenow": 40,
        style: { width: "240px", height: "8px", background: "#ddd" },
      }),
      h("section", { style: { display: "flex", gap: "8px", alignItems: "center" } }, [
        h("button", {
          id: "terms",
          role: "checkbox",
          "aria-checked": String(checked.value),
          onClick: () => (checked.value = !checked.value),
          style: {
            width: "16px",
            height: "16px",
            border: "1px solid #333",
            background: checked.value ? "#333" : "#fff",
          },
        }),
        h("label", { for: "terms" }, `Accept terms (${checked.value})`),
      ]),
      h("section", [
        h("div", { role: "tablist", style: { display: "flex", gap: "4px", background: "#eee", padding: "4px" } }, [
          tabTrigger("account", "Account"),
          tabTrigger("password", "Password"),
        ]),
        h(
          "div",
          {
            id: `panel-${tab.value}`,
            role: "tabpanel",
            "aria-labelledby": `tab-${tab.value}`,
            style: { padding: "8px" },
          },
          tab.value === "account" ? "Account details" : "Change the password",
        ),
      ]),
      button("Open dialog", {
        "aria-haspopup": "dialog",
        "aria-expanded": String(dialogOpen.value),
        onClick: openDialog,
      }),
      h(Teleport, { to: "body" }, [
        dialogOpen.value
          ? h(
              "div",
              {
                role: "dialog",
                "aria-modal": "true",
                "aria-labelledby": "dialog-title",
                style: {
                  position: "fixed",
                  left: "200px",
                  top: "120px",
                  width: "320px",
                  padding: "20px",
                  background: "#fff",
                  border: "1px solid #888",
                  display: "flex",
                  flexDirection: "column",
                  gap: "12px",
                },
              },
              [
                h("h2", { id: "dialog-title" }, "Portalled content"),
                h("div", { style: { display: "flex", gap: "8px" } }, [
                  h("button", { ref: confirm, onClick: () => (dialogOpen.value = false) }, "Confirm"),
                  h("button", { onClick: () => (dialogOpen.value = false) }, "Close"),
                ]),
              ],
            )
          : null,
      ]),
    ]),
};

createApp(App).mount("#app");
