use crate::aot::{
    abi::op,
    entry::{
        tests::{compile, fixture},
        Instance,
    },
    Image,
};

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn regexp_own_properties_shadow_inherited_accessors() {
    fixture(
        r#"(name: string) {
            const re = /a/gi;
            const before = Object.getOwnPropertyNames(re).join();
            const inherited = re[name];
            Object.defineProperty(re, name, {value: "custom", configurable: true});
            const override = re[name];
            const direct = [re.source, re.flags, re.global].join();
            Reflect.deleteProperty(re, name);
            return [before, inherited, override, direct, re[name]].join("|");
        }"#,
        |m, f| {
            for (name, expected) in [
                ("source", "lastIndex|a|custom|custom,gi,true|a"),
                ("flags", "lastIndex|gi|custom|a,custom,true|gi"),
                ("global", "lastIndex|true|custom|a,gi,custom|true"),
            ] {
                let key = m.string(name).unwrap();
                // SAFETY: the fixture reads a rooted key in its own synchronous realm.
                let result = unsafe { m.call(f, &[key]) }.unwrap();
                assert_eq!(m.text(&result).unwrap(), expected, "{name}");
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn flat_programs_match_latin1_and_utf16_and_finish_from_vm_bounds() {
    let bytes = compile(
        r#"
        const pattern = /(?<word>f.o)(bar)?/diu;
        globalThis.run = (s:string) => pattern.exec(s);
        globalThis.inspect = (m:RegExpExecArray) =>
            [m[0],m[1],m[2],m.index,m.groups!.word,m.indices!.groups!.word!.join(",")].join("|");
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    for slot in [
        op::REG_EXP_MATCH_FLAT_PROGRAM8,
        op::REG_EXP_MATCH_FLAT_PROGRAM16,
        op::REG_EXP_MATCH_LITERAL,
    ] {
        assert!(image.uses(slot));
    }
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: the module runs synchronous matches on a rooted RegExp and flat strings.
    unsafe {
        m.evaluate(1).unwrap();
        let run = m.global("run").unwrap();
        let inspect = m.global("inspect").unwrap();
        for (text, expected, offsets) in [
            ("éFoobar", "Foobar|Foo|bar|1|Foo|1,4", [1, 7, 1, 4, 4, 7]),
            ("🦀f🦀o", "f🦀o|f🦀o||2|f🦀o|2,6", [2, 6, 2, 6, -1, -1]),
        ] {
            let input = m.string(text).unwrap();
            let hit = m.call(&run, &[input]).unwrap();
            let output: Vec<_> = m.layout.regexp_output[..3]
                .iter()
                .flat_map(|&p| [p as i32, (p >> 32) as i32])
                .collect();
            assert_eq!(output, offsets);
            m.collect(true);
            let rendered = m.call(&inspect, &[hit]).unwrap();
            assert_eq!(m.text(&rendered).unwrap(), expected);
        }
        let input = m.string("miss").unwrap();
        assert!(m.call(&run, &[input]).unwrap().is_null());
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn regexp_native_exec_match_search_and_match_all() {
    let bytes = compile(
        r#"
        globalThis.match = (s:string) => s.match(/[a-z]+/gi)!.join(",");
        globalThis.search = (s:string) => s.search(/bar/i);
        globalThis.exec = (s:string) => /(?<foo>f.o)(bar)?/di.exec(s);
        globalThis.inspect = (m:RegExpExecArray) => [m[0],m[1],m[2],m.index,m.input,m.groups!.foo,m.indices![1]![0],m.indices!.groups!.foo![1]].join("|");
        globalThis.all = (s:string) => {
            const re = /(\w+)/g;
            re.lastIndex=3;
            const iter = s.matchAll(re);
            const first = iter.next();
            const end = iter.next();
            return [first.value![1],first.value!.index,end.done,re.lastIndex].join("|");
        };
        globalThis.empty = (s:string) => Array.from(s.matchAll(/(?:)/gu)).map(m=>m.index).join("-");
        globalThis.compile = (s:string) => {
            const re = new RegExp("unused");
            re.compile(s,"g");
            return re;
        };
        globalThis.reuse = (re:RegExp) => re.toString()+" "+re.test("FOO")+" "+re.lastIndex;
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: this module uses synchronous regular expression, iterator and array methods.
    unsafe {
        m.evaluate(1).unwrap();
        for (name, input, inspect, expected) in [
            ("match", "🦀Foo Bar", None, "Foo,Bar"),
            ("search", "🦀foo BAR", None, "6"),
            (
                "exec",
                "🦀Foo!",
                Some("inspect"),
                "Foo|Foo||2|🦀Foo!|Foo|2|5",
            ),
            ("all", "ab 👀Foo!", None, "Foo|5|true|3"),
            ("empty", "a🦀", None, "0-1-3"),
            ("compile", "FO+", Some("reuse"), "/FO+/g true 3"),
        ] {
            let f = m.global(name).unwrap();
            let input = m.string(input).unwrap();
            let mut value = m
                .call(&f, &[input])
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            m.collect(true);
            if let Some(inspect) = inspect {
                let inspect = m.global(inspect).unwrap();
                value = m.call(&inspect, &[value]).unwrap();
            }
            if name == "search" {
                assert_eq!(value.as_number(), Some(6.));
            } else {
                assert_eq!(m.text(&value).unwrap(), expected, "{name}");
            }
        }
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn regexp_escape_quotes_syntax_white_space_and_lone_surrogates() {
    fixture("(s:string) { return RegExp.escape(s); }", |m, f| {
        for (s, expected) in [
            ("foo-bar[+]", "\\x66oo\\x2dbar\\[\\+\\]"),
            ("1a/b.\n !", r"\x31a\/b\.\n\x20\x21"),
            ("🦀€\u{2028}", r"🦀€\u2028"),
        ] {
            let value = m.string(s).unwrap();
            // SAFETY: the probe only escapes one rooted string.
            let escaped = unsafe { m.call(f, &[value]) }.unwrap();
            assert_eq!(m.text(&escaped).unwrap(), expected);
        }
    });
    fixture(
        "(){return RegExp.escape(String.fromCharCode(0xd800));}",
        |m, f| {
            // SAFETY: the probe constructs a single lone surrogate.
            let escaped = unsafe { m.call(f, &[]) }.unwrap();
            assert_eq!(m.text(&escaped).unwrap(), r"\ud800");
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn regexp_dynamic_methods_handle_backreferences_index_state_and_unicode() {
    fixture(
        r#"(s:string,k:string) {
        const re = new RegExp("(?<=x)(.)\\1","gui");
        re.lastIndex = 1;
        if(k==="exec") {
            const m = re[k](s)!;
            const index = re.lastIndex;
            return [m[0],m.index,index,re[k](s)===null,re.lastIndex].join("|");
        }
        const m = s[k](re);
        if(k==="match") return [m.length,m[0],re.lastIndex].join("|");
        if(k==="matchAll") return [m.next().value[1],m.next().done,re.lastIndex].join("|");
        return [m,re.lastIndex].join("|");
    }"#,
        |m, f| {
            for (k, expected) in [
                ("exec", "Яя|3|5|true|0"),
                ("match", "1|Яя|0"),
                ("search", "3|1"),
                ("matchAll", "Я|true|1"),
            ] {
                let args = [m.string("🦀xЯя").unwrap(), m.string(k).unwrap()];
                // SAFETY: the entry accesses a single dynamic RegExp and synchronous string methods.
                let result = unsafe { m.call(f, &args) }.unwrap_or_else(|e| panic!("{k}: {e}"));
                assert_eq!(m.text(&result).unwrap(), expected, "{k}");
                m.collect(true);
            }
        },
    );
}
