use heatel::Budget;
use heatel::shader::Shader;

#[path = "common/kv3.rs"]
mod kv3;
#[path = "support/wire_builders.rs"]
mod wire;
use kv3::{K, kv3_file, s};
use wire::{resource, words};

const SPIRV: [u32; 5] = [0x0723_0203, 0x0001_0000, 0, 1, 0];

fn shader_file(data: K, stream: &[u8]) -> Vec<u8> {
    let mut file = resource(&[(b"DATA", kv3_file(&data))]);
    file[6..8].copy_from_slice(&72u16.to_le_bytes());
    file.extend(stream);
    file
}

fn test_program(stream_len: usize, entry_end: u32, bytecode_index: i64) -> K {
    let combo = |name, minimum, maximum, stride| {
        K::Obj(vec![
            ("m_szName", s(name)),
            ("m_nMin", K::Int(minimum)),
            ("m_nMax", K::Int(maximum)),
            ("m_nComboIndexValue", K::UInt(stride)),
        ])
    };
    K::Obj(vec![
        ("m_staticComboArray", K::Arr(vec![combo("S_MODE", 1, 2, 1)])),
        ("m_dynamicComboArray", K::Arr(vec![combo("D_LOD", 0, 8, 1)])),
        (
            "m_variableDescriptionArray",
            K::Arr(vec![K::Obj(vec![
                ("m_szName", s("g_flStrength")),
                ("m_type", K::Int(1)),
                ("m_flDefault", K::Arr(vec![K::Float(0.25)])),
            ])]),
        ),
        ("m_staticComboIDs", K::Arr(vec![K::Int(1)])),
        (
            "m_staticComboData",
            K::Arr(vec![K::Obj(vec![
                ("m_dynamicComboIDs", K::Arr(vec![K::Int(8)])),
                ("m_byteCodeIndex", K::Arr(vec![K::Int(bytecode_index)])),
                ("m_nByteCodeDataIdx", K::Int(0)),
                ("m_nConstantBufferSize", K::Int(32)),
                ("m_constantBufferBindingArray", K::Arr(vec![K::Int(0x0102)])),
                ("m_dynamicComboVars", K::Arr(vec![K::UInt(0x0000_0004)])),
                (
                    "m_dynamicComboVarsRef",
                    K::Arr(vec![K::Obj(vec![
                        ("m_indexAndRegisterOffsetStart", K::Int(0)),
                        ("m_indexAndRegisterOffsetCount", K::Int(1)),
                        ("m_nFirstConstantElement", K::Int(0)),
                    ])]),
                ),
            ])]),
        ),
        (
            "m_byteCodeData",
            K::Arr(vec![K::Obj(vec![
                ("m_nOffs", K::Int(3)),
                ("m_nSize", K::Int(stream_len as i64)),
                (
                    "m_offs",
                    K::Arr(vec![K::UInt(0), K::UInt(4), K::UInt(entry_end.into())]),
                ),
                (
                    "m_hash",
                    K::Arr(vec![
                        hash(1),
                        K::Obj(vec![("m_nHashChar", K::Blob(vec![2; 16]))]),
                    ]),
                ),
            ])]),
        ),
    ])
}

fn hash(value: i64) -> K {
    K::Obj(vec![("m_nHashChar", K::Arr(vec![K::Int(value); 16]))])
}

fn bytecode_block(compressed: bool) -> (Vec<u8>, u32) {
    let mut decoded = words(&[7, 6, 20]);
    decoded.extend(words(&SPIRV));
    let len = decoded.len() as u32;
    let mut packed = Vec::new();
    if compressed {
        // Single-segment Zstandard frame with one raw last block.
        packed.extend([0x28, 0xb5, 0x2f, 0xfd, 0x20, len as u8]);
        packed.extend_from_slice(&(len << 3 | 1).to_le_bytes()[..3]);
    }
    packed.extend(decoded);
    let mut frame = words(&[
        if compressed { -2i32 } else { -1 } as u32,
        len,
        packed.len() as u32,
    ]);
    frame.extend(packed);
    (frame, len)
}

#[test]
fn resolves_sparse_combos_and_reads_the_selected_spirv_and_layout() {
    for compressed in [false, true] {
        let (block, end) = bytecode_block(compressed);
        let stream = [&[0; 3], block.as_slice()].concat();
        let file = shader_file(test_program(block.len(), end, 1), &stream);
        let shader = Shader::parse(&file).unwrap();

        assert_eq!(shader.static_combo_id(|_| Some(2)).unwrap(), 1);
        assert_eq!(shader.dynamic_combo_id(|_| Some(8)).unwrap(), 8);
        let parameter = shader.parameters().next().unwrap().unwrap();
        assert_eq!(parameter.name, "g_flStrength");
        assert_eq!(parameter.float_default(), Some(0.25));

        let variant = shader.variant(1, 8).unwrap();
        let binding = variant.bindings().next().unwrap().unwrap();
        assert_eq!(binding.parameter.name, parameter.name);
        assert_eq!(binding.register_offset, 4);
        let constants = variant.constant_buffer.unwrap();
        assert_eq!(
            (constants.size, constants.descriptor_set, constants.slot),
            (32, 1, 2)
        );

        let bytecode = variant.bytecode.unwrap();
        assert_eq!(bytecode.hash, [2; 16]);
        let decoded = bytecode.decode(None, &mut Budget::default()).unwrap();
        assert_eq!(decoded.spirv().unwrap().bytes, words(&SPIRV));
        assert_eq!(
            shader.variant(1, 0).err().unwrap().to_string(),
            "VCS: dynamic combo 0 is absent from static combo 1"
        );
    }
}

#[test]
fn reads_features_from_the_nested_program() {
    let program = K::Obj(vec![(
        "m_staticComboArray",
        K::Arr(vec![K::Obj(vec![
            ("m_szName", s("F_CUTOUT")),
            ("m_nMin", K::Int(0)),
            ("m_nMax", K::Int(1)),
            ("m_nComboIndexValue", K::UInt(1)),
            ("m_stringArray", K::Arr(vec![s("Off"), s("On")])),
        ])]),
    )]);
    let file = shader_file(K::Obj(vec![("m_programData", program)]), &[]);
    let shader = Shader::parse(&file).unwrap();
    let feature = shader.features().next().unwrap().unwrap();
    assert_eq!(feature.name, "F_CUTOUT");
    assert_eq!(feature.state_names[1].as_str(), Some("On"));
}

#[test]
fn rejects_a_module_range_past_the_decoded_block() {
    let (block, end) = bytecode_block(false);
    let stream = [&[0; 3], block.as_slice()].concat();
    let file = shader_file(test_program(block.len(), end + 1, 1), &stream);
    let shader = Shader::parse(&file).unwrap();
    assert_eq!(
        shader.variant(1, 8).err().unwrap().to_string(),
        "VCS: bytecode entry 1 range 4..33 exceeds the 32-byte block"
    );
}

#[test]
fn rejects_a_bytecode_frame_past_the_resource_stream() {
    let (block, end) = bytecode_block(false);
    let stream = [&[0; 3], block.as_slice()].concat();
    let file = shader_file(test_program(block.len() + 1, end, 1), &stream);
    let shader = Shader::parse(&file).unwrap();
    assert_eq!(
        shader.variant(1, 8).err().unwrap().to_string(),
        "VCS: bytecode block 0 is outside the resource stream"
    );
}
