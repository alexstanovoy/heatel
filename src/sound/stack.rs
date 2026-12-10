use crate::Budget;
use crate::error::{Result, malformed};
use crate::kv3::Value;
use crate::sound::SoundEventGraph;

const MAX_OPERATORS: usize = 4096;

/// One named operator in an executable sound stack. Field values keep their authored types,
/// including references such as `@public.volume`.
#[derive(Clone, Copy, Debug)]
pub struct SoundOperator<'a> {
    /// Name addressed by connections and jumps within the stack.
    pub name: &'a str,
    /// Operator class, such as `math_float`.
    pub kind: &'a str,
    /// Authored fields and operator variables.
    pub fields: &'a Value,
}

impl SoundEventGraph {
    /// Reads the named stack's operators in execution order. Both the compiled KV3 array and the
    /// legacy KV1 dictionary use file order. An unknown stack returns `Ok(None)`.
    ///
    /// An operator without a name or class, a malformed list, or a stack with more than 4096
    /// operators returns an error. The list allocation is charged to `budget`.
    pub fn stack_operators(
        &self,
        name: &str,
        budget: &mut Budget,
    ) -> Result<Option<Vec<SoundOperator<'_>>>> {
        self.stack_definition(name)
            .map(|stack| read_operators(name, stack, budget))
            .transpose()
    }
}

fn read_operators<'a>(
    stack: &str,
    definition: &'a Value,
    budget: &mut Budget,
) -> Result<Vec<SoundOperator<'a>>> {
    if let Some(array) = definition.get("operators") {
        let operators = array.as_array().ok_or_else(|| {
            malformed(
                "vsndstck",
                format!("stack {stack}: operators is not an array"),
            )
        })?;
        return collect_operators(
            stack,
            operators.len(),
            operators
                .iter()
                .map(|fields| (fields.str_field("name"), fields)),
            budget,
        );
    }

    let definition = definition.as_object().ok_or_else(|| {
        malformed(
            "vsndstck",
            format!("stack {stack}: definition is not an object"),
        )
    })?;
    let operators = || {
        definition
            .iter()
            .filter(|(key, _)| *key != "_system_properties")
    };
    collect_operators(
        stack,
        operators().take(MAX_OPERATORS + 1).count(),
        operators().map(|(key, fields)| (Some(key), fields)),
        budget,
    )
}

fn collect_operators<'a>(
    stack: &str,
    count: usize,
    operators: impl Iterator<Item = (Option<&'a str>, &'a Value)>,
    budget: &mut Budget,
) -> Result<Vec<SoundOperator<'a>>> {
    if count > MAX_OPERATORS {
        return Err(malformed(
            "vsndstck",
            format!("stack {stack}: more than {MAX_OPERATORS} operators"),
        ));
    }
    budget.slots::<SoundOperator<'_>>(count)?;
    let mut result = Vec::with_capacity(count);
    for (index, (name, fields)) in operators.enumerate() {
        let name = name.filter(|name| !name.is_empty()).ok_or_else(|| {
            malformed(
                "vsndstck",
                format!("stack {stack}: operator {index} has no name"),
            )
        })?;
        let kind = fields
            .str_field("operator")
            .filter(|kind| !kind.is_empty())
            .ok_or_else(|| {
                malformed(
                    "vsndstck",
                    format!("stack {stack}: operator {name} has no class"),
                )
            })?;
        result.push(SoundOperator { name, kind, fields });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Resource;

    fn resource(version: u16, definition: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(28 + definition.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&12u16.to_le_bytes());
        bytes.extend_from_slice(&version.to_le_bytes());
        bytes.extend_from_slice(&8u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(b"DATA");
        bytes.extend_from_slice(&8u32.to_le_bytes());
        bytes.extend_from_slice(&(definition.len() as u32).to_le_bytes());
        bytes.extend_from_slice(definition);
        bytes
    }

    fn graph(bytes: &[u8]) -> SoundEventGraph {
        let mut graph = SoundEventGraph::default();
        graph
            .read_stacks(&Resource::parse(bytes).unwrap(), &mut Budget::default())
            .unwrap();
        graph
    }

    #[test]
    fn stack_operators_keep_kv3_order_and_references() {
        let bytes = resource(1, br#"<!-- kv3 encoding:text:version{e21c7f3c-8a33-41c5-9977-a76d3a32aa0d} format:generic:version{7412167c-06e9-4698-aff2-e63eb59037e7} -->
            { test = { operators = [
                { name = "z" operator = "util_null" },
                { name = "a" operator = "math_float" input1 = "@z.value" }
            ] } }"#);
        let graph = graph(&bytes);
        let ops = graph
            .stack_operators("test", &mut Budget::default())
            .unwrap()
            .unwrap();
        assert_eq!(ops.iter().map(|op| op.name).collect::<Vec<_>>(), ["z", "a"]);
        assert_eq!(ops[1].kind, "math_float");
        assert_eq!(ops[1].fields.str_field("input1"), Some("@z.value"));
    }

    #[test]
    fn stack_operators_read_legacy_names_in_file_order() {
        let mut definition = [8u32, 1, 8, 9]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        definition.extend_from_slice(
            b"test\0test { z { operator util_null } a { operator math_float } }\0",
        );
        let graph = graph(&resource(0, &definition));
        let ops = graph
            .stack_operators("test", &mut Budget::default())
            .unwrap()
            .unwrap();
        assert_eq!(
            ops.iter().map(|op| (op.name, op.kind)).collect::<Vec<_>>(),
            [("z", "util_null"), ("a", "math_float")]
        );
    }

    #[test]
    fn malformed_operator_error_names_the_stack_and_operator() {
        let mut graph = SoundEventGraph::default();
        graph
            .add_stacks(
                Value::object([(
                    "test",
                    Value::object([(
                        "operators",
                        Value::from_array([Value::object([("name", "broken")])]),
                    )]),
                )]),
                &mut Budget::default(),
            )
            .unwrap();
        let error = graph
            .stack_operators("test", &mut Budget::default())
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "vsndstck: stack test: operator broken has no class"
        );
    }

    #[test]
    fn stack_operator_list_is_budgeted() {
        let stack = Value::object([("first", Value::object([("operator", "util_null")]))]);
        let error = read_operators("test", &stack, &mut Budget::named("stack operator list"));
        assert!(error.is_ok());
        let error = read_operators(
            "test",
            &stack,
            &mut Budget::with_limit("stack operator list", 1),
        )
        .unwrap_err();
        assert!(error.to_string().starts_with("stack operator list: takes "));
    }
}
