//! Panorama layout (`.vxml_c`) and stylesheet (`.vcss_c`) decoding and safety tests.

use heatel::kv3::Value;
use heatel::panorama::{
    Attribute, Combinator, CompoundSelector, Declaration, Define, ImageRef, Layout, Panel,
    PseudoClass, Rule, Selector, SelectorSegment, Snippet, StyleInclude, layout_from_kv3,
    parse_css, parse_css_in, read_layout, read_style, read_style_in,
};
use heatel::{Budget, Error};

#[path = "support/wire_builders.rs"]
mod wire;
use wire::resource;

fn kv3_attr(name: &str, value: &str) -> Value {
    Value::object([
        ("eType", Value::from("PANEL_ATTRIBUTE")),
        ("name", Value::from(name)),
        (
            "child",
            Value::object([
                ("eType", Value::from("PANEL_ATTRIBUTE_VALUE")),
                ("name", Value::from(value)),
            ]),
        ),
    ])
}

fn kv3_panel(kind: &str, children: Vec<Value>) -> Value {
    Value::object([
        ("eType", Value::from("PANEL")),
        ("name", Value::from(kind)),
        ("vecChildren", Value::Array(children)),
    ])
}

fn build_vcss_data(crc32: u32, images: &[(&str, u16, u16, u32)], css: &str) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&crc32.to_le_bytes());
    data.extend_from_slice(&(images.len() as u16).to_le_bytes());
    for &(path, w, h, img_crc) in images {
        data.extend_from_slice(path.as_bytes());
        data.push(0);
        data.extend_from_slice(&w.to_le_bytes());
        data.extend_from_slice(&h.to_le_bytes());
        data.extend_from_slice(&img_crc.to_le_bytes());
    }
    data.extend_from_slice(css.as_bytes());
    resource(&[(b"DATA", data)])
}

#[test]
fn decodes_layout_tree_includes_snippets_and_attributes() {
    let ast = Value::object([(
        "m_AST",
        Value::object([(
            "m_pRoot",
            Value::object([
                ("eType", Value::from("ROOT")),
                (
                    "vecChildren",
                    Value::Array(vec![
                        Value::object([
                            ("eType", Value::from("STYLES")),
                            (
                                "vecChildren",
                                Value::Array(vec![
                                    Value::object([
                                        ("eType", Value::from("INCLUDE")),
                                        (
                                            "child",
                                            Value::object([
                                                ("eType", Value::from("REFERENCE_COMPILED")),
                                                ("name", Value::from("panorama/styles/base.vcss")),
                                            ]),
                                        ),
                                    ]),
                                    Value::object([
                                        ("eType", Value::from("INCLUDE")),
                                        (
                                            "child",
                                            Value::object([
                                                ("eType", Value::from("REFERENCE_COMPILED")),
                                                ("name", Value::from("panorama/styles/menu.vcss")),
                                            ]),
                                        ),
                                    ]),
                                ]),
                            ),
                        ]),
                        Value::object([
                            ("eType", Value::from("SNIPPETS")),
                            (
                                "child",
                                Value::object([
                                    ("eType", Value::from("SNIPPET")),
                                    ("name", Value::from("Row")),
                                    (
                                        "child",
                                        kv3_panel(
                                            "Label",
                                            vec![
                                                kv3_attr("class", "RowLabel Highlight"),
                                                kv3_attr("text", "#Row_Text"),
                                            ],
                                        ),
                                    ),
                                ]),
                            ),
                        ]),
                        kv3_panel(
                            "Panel",
                            vec![
                                kv3_attr("id", "TopBar"),
                                kv3_attr("class", "LeftRightFlow  Visible"),
                                kv3_attr("hittest", "false"),
                                kv3_panel(
                                    "RadioButton",
                                    vec![
                                        kv3_attr("id", "TopBarHome"),
                                        kv3_attr("group", "MainTabs"),
                                        kv3_attr("selected", "true"),
                                    ],
                                ),
                            ],
                        ),
                    ]),
                ),
            ]),
        )]),
    )]);

    let layout = layout_from_kv3(&ast, &mut Budget::default()).expect("valid layout AST");
    assert_eq!(
        layout,
        Layout {
            styles: vec![
                StyleInclude {
                    path: "panorama/styles/base.vcss".into()
                },
                StyleInclude {
                    path: "panorama/styles/menu.vcss".into()
                },
            ],
            scripts: Vec::new(),
            snippets: vec![Snippet {
                name: "Row".into(),
                panel: Panel {
                    kind: "Label".into(),
                    id: None,
                    classes: vec!["RowLabel".into(), "Highlight".into()],
                    attributes: vec![Attribute {
                        name: "text".into(),
                        value: "#Row_Text".into(),
                    }],
                    children: Vec::new(),
                },
            }],
            root: Some(Panel {
                kind: "Panel".into(),
                id: Some("TopBar".into()),
                classes: vec!["LeftRightFlow".into(), "Visible".into()],
                attributes: vec![Attribute {
                    name: "hittest".into(),
                    value: "false".into(),
                }],
                children: vec![Panel {
                    kind: "RadioButton".into(),
                    id: Some("TopBarHome".into()),
                    classes: Vec::new(),
                    attributes: vec![
                        Attribute {
                            name: "group".into(),
                            value: "MainTabs".into(),
                        },
                        Attribute {
                            name: "selected".into(),
                            value: "true".into(),
                        },
                    ],
                    children: Vec::new(),
                }],
            }),
        }
    );
    assert_eq!(layout.root.as_ref().unwrap().attr("hittest"), Some("false"));
}

#[test]
fn decodes_vcss_images_imports_defines_keyframes_and_selectors() {
    let css = r#"
        /* comment */
        @import url("s2r://panorama/styles/shared.vcss");
        @define accentColor: #36AEEA;
        @define fadeDur: 0.25s;
        .AspectRatio21x9:not(.SeasonalBattlePassPage) #21x9Hack,
        #TopBar > Label.TitleFont:hover:selected {
            width: 100%;
            height: 62px;
            color: gradient( linear, 0% 0%, 0% 100%, from( #4f545a, to( #777f88 ));
            background-color: accentColor;
        }
        @keyframes 'Pulse' {
            0% { opacity: 0.2; }
            100% { opacity: 1.0; }
        }
    "#;
    let bytes = build_vcss_data(
        0x1234_5678,
        &[(
            "panorama/images/topbar/topbar_png.vtex",
            1920,
            164,
            0xDEAD_BEEF,
        )],
        css,
    );

    let sheet = read_style(&bytes).expect("valid vcss_c");
    assert_eq!(sheet.crc32, 0x1234_5678);
    assert_eq!(
        sheet.images,
        vec![ImageRef {
            path: "panorama/images/topbar/topbar_png.vtex".into(),
            width: 1920,
            height: 164,
            crc32: 0xDEAD_BEEF,
        }]
    );
    assert_eq!(sheet.imports, vec!["s2r://panorama/styles/shared.vcss"]);
    assert_eq!(
        sheet.defines,
        vec![
            Define {
                name: "accentColor".into(),
                value: "#36AEEA".into(),
            },
            Define {
                name: "fadeDur".into(),
                value: "0.25s".into(),
            },
        ]
    );
    assert_eq!(sheet.rules.len(), 1);
    let rule = &sheet.rules[0];
    assert_eq!(
        rule,
        &Rule {
            selectors: vec![
                Selector {
                    segments: vec![
                        SelectorSegment {
                            combinator: None,
                            compound: CompoundSelector {
                                tag: None,
                                id: None,
                                classes: vec!["AspectRatio21x9".into()],
                                pseudos: vec![PseudoClass::Not(Box::new(CompoundSelector {
                                    tag: None,
                                    id: None,
                                    classes: vec!["SeasonalBattlePassPage".into()],
                                    pseudos: Vec::new(),
                                }))],
                            },
                        },
                        SelectorSegment {
                            combinator: Some(Combinator::Descendant),
                            compound: CompoundSelector {
                                tag: None,
                                id: Some("21x9Hack".into()),
                                classes: Vec::new(),
                                pseudos: Vec::new(),
                            },
                        },
                    ],
                },
                Selector {
                    segments: vec![
                        SelectorSegment {
                            combinator: None,
                            compound: CompoundSelector {
                                tag: None,
                                id: Some("TopBar".into()),
                                classes: Vec::new(),
                                pseudos: Vec::new(),
                            },
                        },
                        SelectorSegment {
                            combinator: Some(Combinator::Child),
                            compound: CompoundSelector {
                                tag: Some("Label".into()),
                                id: None,
                                classes: vec!["TitleFont".into()],
                                pseudos: vec![PseudoClass::Hover, PseudoClass::Selected],
                            },
                        },
                    ],
                },
            ],
            declarations: vec![
                Declaration {
                    property: "width".into(),
                    value: "100%".into(),
                },
                Declaration {
                    property: "height".into(),
                    value: "62px".into(),
                },
                Declaration {
                    property: "color".into(),
                    value: "gradient( linear, 0% 0%, 0% 100%, from( #4f545a, to( #777f88 ))".into(),
                },
                Declaration {
                    property: "background-color".into(),
                    value: "accentColor".into(),
                },
            ],
        }
    );
    assert_eq!(rule.selectors[0].specificity(), (1, 2, 0));
    assert_eq!(rule.selectors[1].specificity(), (1, 3, 1));
    assert_eq!(sheet.keyframes.len(), 1);
    assert_eq!(sheet.keyframes[0].name, "Pulse");
    assert_eq!(sheet.keyframes[0].stops.len(), 2);
}

#[test]
fn rejects_deeply_nested_layout_and_not_selectors_and_tight_budgets() {
    // 1. Excessive layout nesting (> 128).
    let mut deep = kv3_panel("Panel", vec![]);
    for _ in 0..140 {
        deep = kv3_panel("Panel", vec![deep]);
    }
    let ast = Value::object([(
        "m_AST",
        Value::object([(
            "m_pRoot",
            Value::object([
                ("eType", Value::from("ROOT")),
                ("vecChildren", Value::Array(vec![deep])),
            ]),
        )]),
    )]);
    let err = layout_from_kv3(&ast, &mut Budget::default()).unwrap_err();
    assert!(
        matches!(err, Error::Malformed { what: "vxml", .. }),
        "unexpected error: {err}"
    );

    // 2. Excessive :not() nesting (> 4).
    let css = ".a:not(.b:not(.c:not(.d:not(.e:not(.f))))) { width: 1px; }";
    let err = parse_css(css).unwrap_err();
    assert!(
        matches!(err, Error::Malformed { what: "vcss", .. }),
        "unexpected error: {err}"
    );

    // 3. Budget exhaustion refuses allocation cleanly.
    let err = parse_css_in("#A { width: 10px; height: 20px; }", &mut Budget::new(16)).unwrap_err();
    assert!(matches!(err, Error::Malformed { .. }));

    // 4. Truncated vcss_c DATA block claiming thousands of images fails cleanly.
    let mut bad = Vec::new();
    bad.extend_from_slice(&0u32.to_le_bytes());
    bad.extend_from_slice(&20_000u16.to_le_bytes());
    let file = resource(&[(b"DATA", bad)]);
    let err = read_style_in(&file, &mut Budget::default()).unwrap_err();
    assert!(matches!(err, Error::Malformed { what: "vcss", .. }));

    // 5. Missing LaCo block in vxml_c fails cleanly.
    let file = resource(&[(b"DATA", vec![0; 6])]);
    let err = read_layout(&file).unwrap_err();
    assert!(matches!(err, Error::Malformed { what: "vxml", .. }));

    // 6. Invalid UTF-8 in vcss_c CSS tail fails cleanly.
    let mut bad_utf8 = Vec::new();
    bad_utf8.extend_from_slice(&0u32.to_le_bytes());
    bad_utf8.extend_from_slice(&0u16.to_le_bytes());
    bad_utf8.extend_from_slice(&[0xFF, 0xFE, 0xFD]);
    let file = resource(&[(b"DATA", bad_utf8)]);
    let err = read_style(&file).unwrap_err();
    assert!(matches!(err, Error::Malformed { what: "vcss", .. }));
}

#[test]
fn parses_all_panorama_pseudos_and_inline_comments() {
    let css = "Panel:hover:active:selected:disabled:enabled:focus:descendantfocus:parentdisabled { opacity: /* mid */ 0.5; }";
    let sheet = parse_css(css).expect("all pseudos parse");
    assert_eq!(sheet.rules.len(), 1);
    assert_eq!(
        sheet.rules[0].selectors[0].segments[0].compound.pseudos,
        vec![
            PseudoClass::Hover,
            PseudoClass::Active,
            PseudoClass::Selected,
            PseudoClass::Disabled,
            PseudoClass::Enabled,
            PseudoClass::Focus,
            PseudoClass::DescendantFocus,
            PseudoClass::ParentDisabled,
        ]
    );
    assert_eq!(sheet.rules[0].declarations[0].value, "0.5");
}

#[test]
fn untrusted_multibyte_css_and_escapes_never_panic() {
    // Escaped multibyte UTF-8 inside quotes combined with inline comments, selectors,
    // unknown at-rules, and unterminated constructs must never split a UTF-8 char boundary.
    let cases = [
        r#"Panel { content: "\é" /* comment */; }"#,
        r#"Panel { content: "\€" /* c */; width: 10px; }"#,
        r#"Panel { content: "\😀" /* c */; }"#,
        r#"Panel { content: "\é"#,
        r#"@unknown "\é" { foo: "\é"; }"#,
        r#"@define x: "\é" /* c */;"#,
        r#"é { color: red; }"#,
        r#"Panel é > Label:not(é) { width: 1px; }"#,
        r#"Panel:nth-child(é) { width: 1px; }"#,
        r#"/* é */ Panel { width: /* é */ 1px; }"#,
        r#"/* unterminated é"#,
        r#"// unterminated é"#,
        r#"Panel { content: "\\"; /* é */ }"#,
        r#"Panel { content: "\"/*é*/"; }"#,
    ];
    for css in cases {
        let _ = parse_css(css);
    }

    // Deterministic fuzz-style sweep mixing ASCII CSS tokens with 2/3/4-byte UTF-8 chars.
    let alphabet: &[&str] = &[
        " ",
        "\n",
        "{",
        "}",
        ";",
        ":",
        ",",
        ">",
        "(",
        ")",
        ".",
        "#",
        "@",
        "\"",
        "'",
        "\\",
        "/*",
        "*/",
        "//",
        "a",
        "é",
        "€",
        "😀",
        "not",
        "define",
        "import",
        "keyframes",
    ];
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next_u64 = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..512 {
        let len = (next_u64() % 40) as usize;
        let mut css = String::new();
        for _ in 0..len {
            let idx = (next_u64() as usize) % alphabet.len();
            css.push_str(alphabet[idx]);
        }
        let _ = parse_css(&css);
    }
}

#[test]
fn rejects_excessive_selector_segments() {
    let mut sel = String::from(".a");
    for i in 0..20 {
        sel.push_str(&format!(" .s{i}"));
    }
    let css = format!("{sel} {{ width: 1px; }}");
    let err = parse_css(&css).unwrap_err();
    assert!(
        matches!(err, Error::Malformed { what: "vcss", .. }),
        "unexpected error: {err}"
    );
}
