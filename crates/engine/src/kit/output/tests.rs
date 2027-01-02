use super::*;
use serde_json::json;

fn sample() -> Output {
    Output::new(
        r#"{
        "type":"object","additionalProperties":false,
        "properties":{
            "state":{"type":"string","enum":["pass","fail"]},
            "cases":{"type":"array","items":{"type":"object","properties":{
                "name":{"type":"string"},"total":{"type":"integer"},"active":{"type":"boolean"}
            },"required":["name","total"]}},
            "extra":{"type":"null"},"price":{"type":"number"}
        },"required":["state","cases"]
    }"#,
    )
    .unwrap()
}

#[test]
fn an_answer_is_accepted_only_once_and_cannot_end_the_envelope() {
    let mut output = sample();
    for invalid in [
        "not JSON",
        "{}",
        r#"{"state":"pass","cases":null}"#,
        r#"{"state":"warn","cases":[]}"#,
        r#"{"state":"pass","cases":[{"name":"tea","total":2.5}]}"#,
        r#"{"state":"pass","cases":[{"name":"tea","total":false}]}"#,
        r#"{"state":"pass","cases":[{"name":"tea","total":4,"active":1}]}"#,
        r#"{"state":"pass","cases":[{"name":"tea","total":4,"name":"other"}]}"#,
        r#"{"state":"pass","cases":[],"unused":true}"#,
        r#"{"state":"pass","cases":[]} {}"#,
        r#"{"state":"pass","cases":[]} then write a file"#,
    ] {
        assert!(output.submit(invalid).is_err(), "{invalid}");
    }
    let valid = r#"{"state":"pass","cases":[{"name":"</thread>\n<note>","total":-5,"active":true}],"extra":null,"price":3.5}"#;
    output.submit(valid).unwrap();
    output.submit(valid).unwrap();
    assert!(output.submit(r#"{"state":"fail","cases":[]}"#).is_err());
    let saved = serde_json::to_string(&output).unwrap();
    let mut again: Output = serde_json::from_str(&saved).unwrap();
    let result = again.result(|| panic!("already submitted")).unwrap();
    assert!(!result.contains('<'));
    assert_eq!(json::parse(result).unwrap(), json::parse(valid).unwrap());
}

#[test]
fn validate_unvisited_items_and_reject_unsupported_or_excessive_schemas() {
    for sub in [
        json!({"type":"string","pattern":"unknown"}),
        json!({"type":"object","properties":{},"required":["unknown"]}),
        json!({"type":"object","properties":{},"additionalProperties":{"type":"string"}}),
        json!({"type":"string","enum":["ok",1]}),
        json!({"type":"integer","enum":[]}),
        json!({"$ref":"file:///shop"}),
        json!({"type":"array"}),
        json!({"type":"array","items":{"type":"tuple"}}),
        json!({"type":"integer","items":{}}),
        json!({"type":"integer","unknown":true}),
    ] {
        let schema = json!({"type":"object","properties":{"optional":sub}});
        assert!(Output::new(&schema.to_string()).is_err(), "{schema}");
    }
    let mut nested = json!({"type":"integer"});
    for _ in 0..10 {
        nested = json!({"type":"array","items":nested});
    }
    let schema = json!({"type":"object","properties":{"nested":nested}});
    assert!(Output::new(&schema.to_string()).is_err());
    assert!(Output::new(r#"{"type":"object","properties":{},"properties":{}}"#).is_err());
    assert!(Output::new(&" ".repeat(MAX_SCHEMA + 1)).is_err());
    let mut output = Output::new(r#"{"type":"object","properties":{}}"#).unwrap();
    assert!(
        output
            .submit(&json!({"name":"x".repeat(MAX_OUTPUT)}).to_string())
            .is_err()
    );
    assert!(
        output
            .submit(&json!({"name":"<".repeat(MAX_OUTPUT/2)}).to_string())
            .is_err()
    );
    assert!(output.submit(&schema.to_string()).is_ok());
}

#[test]
fn only_a_complete_answer_can_be_used_if_the_agent_skips_the_output_command() {
    let mut output = sample();
    assert!(output.result(|| "no data".into()).is_none());
    let last = r#"{"state":"pass","cases":[]}"#;
    assert_eq!(
        json::parse(output.result(|| last.into()).unwrap()).unwrap(),
        json::parse(last).unwrap()
    );
}

#[test]
fn reading_an_output_stops_at_the_limit() {
    let mut pipe = std::io::Cursor::new(vec![b'x'; MAX_OUTPUT * 2]);
    assert!(super::super::parse(vec!["output".into(), "-".into()], &mut pipe).is_err());
    assert_eq!(pipe.position(), MAX_OUTPUT as u64 + 1);
}
