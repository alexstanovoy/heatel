//! Compiled shader KV3, bytecode selection, compressed payloads and Vulkan entries.
#![no_main]

use heatel::Budget;
use heatel::shader::Shader;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut budget = Budget::with_limit("fuzz shader", 32 << 20);
    let Ok(shader) = Shader::parse_in(data, &mut budget) else {
        return;
    };
    let _ = shader.features().try_for_each(|feature| feature.map(drop));
    let _ = shader.parameters().try_for_each(|param| param.map(drop));
    let Ok(dynamic_id) = shader.dynamic_combo_id(|combo| Some(combo.minimum)) else {
        return;
    };
    for static_id in shader.static_ids().take(4).flatten() {
        if let Ok(variant) = shader.variant(static_id, dynamic_id) {
            let _ = variant.bindings().try_for_each(|binding| binding.map(drop));
            if let Some(bytecode) = variant.bytecode
                && let Ok(decoded) = bytecode.decode(None, &mut budget)
            {
                let _ = decoded.spirv();
            }
        }
    }
});
