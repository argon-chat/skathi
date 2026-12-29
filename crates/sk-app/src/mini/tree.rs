use sk_mini_runtime::aot::entry::Instance;
use sk_runtime::JsRuntime;

pub(super) fn install(instance: &mut Instance<'_>) -> Result<(), String> {
    // SAFETY: all registrations run synchronously in the owning redjs context.
    unsafe {
        instance.with_context(|g| {
            JsRuntime::from_raw(g).scope(|rt| {
                rt.install_page_bindings();
                sk_tree::install(rt);
                let std =
                    sk_runtime::host::install_object(g, "__sk_std", redjs::webapi::util::UNDEF);
                super::isolator::install(g, std);
            })
        });
    }
    instance.import_global("document")?;
    instance.import_host_globals()
}

/// # Safety
/// The caller must meet the image and module requirements of `Instance::evaluate`.
pub(super) unsafe fn evaluate(instance: &mut Instance<'_>, module: u32) -> Result<(), String> {
    // SAFETY: the live context is published only for the synchronous evaluation.
    unsafe {
        instance.with_context_mut(|g, m| JsRuntime::from_raw(g).scope(|_| m.evaluate(module)))
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_tree_registration_and_mutation() {
    let compiler = std::env::var_os("SK_AOT_COMPILER").expect("Set SK_AOT_COMPILER to sk-aot");
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(
        "../../packages/runtime/src/std/isolator.ts",
        dir.path().join("isolator.ts"),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("entry.ts"),
        r#"
        import { Isolate, IsolateError, IsolateLevel, IsolateModule, SharedPool, Slot, isolator } from "./isolator";
        declare function __sk_intern(name: string): number;
        declare function __sk_create_root(): number;
        declare function __sk_create_element(tag: number): number;
        declare function __sk_insert(child: number, parent: number, before: number): void;
        declare function __sk_set_element_text(id: number, text: string): void;
        declare function __sk_query(selector: string, root: number, mode: number): string;
        declare function __sk_advise(key: string, message: string): boolean;
        declare function __sk_advised(key: string): boolean;
        declare function __sk_vue_hook(listener: unknown): unknown;

        const first = __sk_advise("mini-test", "test");
        if (!first || !__sk_advised("mini-test") || __sk_advise("mini-test", "test"))
            throw new Error("Host advisories must fire once");
        if (history.length !== 1 || typeof __sk_vue_hook !== "function" || customElements.get("x-test") !== undefined)
            throw new Error("Missing page bindings");
        if ([Isolate, IsolateError, IsolateModule, SharedPool, Slot].some(c => typeof c !== "function"))
            throw new Error("Missing isolator exports");
        const support = isolator.supports(IsolateLevel.Low);
        const isolates = isolator.list();
        if (support.available !== false || !support.reason || !Array.isArray(isolates) || isolates.length !== 0)
            throw new Error("Unexpected isolate support");
        try {
            new SharedPool({ slots: 1, slotSize: 1 });
            throw new Error("Unexpected shared pool");
        } catch (error) {
            if (!(error instanceof DOMException) || !(error instanceof Error) || !Error.isError(error) ||
                error.name !== "NotSupportedError" || !error.message) throw error;
        }
        const root = __sk_create_root();
        const div = __sk_create_element(__sk_intern("div"));
        __sk_insert(div, root, 0);
        __sk_set_element_text(div, "Привет");
        (globalThis as { root?: number }).root = root;
        (globalThis as { child?: number }).child = div;
        (globalThis as { matches?: string }).matches = __sk_query("div", root, 0);
        (globalThis as { tag?: string }).tag = document.createElement("span").tagName;
        (globalThis as { fonts?: unknown }).fonts = document.fonts;
    "#,
    )
    .unwrap();
    let output = std::process::Command::new(compiler)
        .current_dir(dir.path())
        .args(["compile", "entry.ts", "entry.ir", "entry.image"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = std::fs::read(dir.path().join("entry.image")).unwrap();
    let image = sk_mini_runtime::aot::Image::parse(&bytes).unwrap();
    let mut instance = Instance::new(&image).unwrap();
    install(&mut instance).unwrap();
    instance.collect(true);
    // SAFETY: this fixed synchronous entry calls the registered tree and document APIs.
    unsafe { evaluate(&mut instance, 1) }.unwrap();
    assert!(JsRuntime::try_with(|_| ()).is_none());
    instance.collect(true);
    let parent = instance.global("root").unwrap().as_number().unwrap() as u32;
    let child = instance.global("child").unwrap().as_number().unwrap() as u32;
    let matches = instance.global("matches").unwrap();
    assert_eq!(instance.text(&matches).unwrap(), child.to_string());
    let tag = instance.global("tag").unwrap();
    assert_eq!(instance.text(&tag).unwrap(), "SPAN");
    let fonts = instance.global("fonts").unwrap();
    assert!(!fonts.is_undefined() && !fonts.is_null());
    sk_tree::with_tree(|tree| {
        assert_eq!(tree.node(parent).unwrap().children, [child]);
        let node = tree.node(child).unwrap();
        assert_eq!(node.parent, parent);
        assert_eq!(tree.name(node.tag), "div");
        assert_eq!(node.text, "Привет");
    });
}
