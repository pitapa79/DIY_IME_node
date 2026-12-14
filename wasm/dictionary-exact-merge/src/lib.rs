//! Combine only the outputs of text.dictionary-exact@1. No dictionary access.
use diy_ime2_nodes::{
    Candidate, ChoiceOption, Packet,
    guest::service::{ServiceContext, ServiceNode, ServiceStep},
    node::{CoreError, InputPort, Inputs, NodeDefinition, OutputValue, Port, RootConstraint},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc};

pub struct Merge;
const PORTS: [&str; 4] = ["a", "b", "c", "d"];
const LIMIT: usize = 64;

fn invalid() -> CoreError {
    CoreError::new("dictionary-result", "inconsistent exact lookup results")
}

fn count(config: &Value) -> Result<usize, CoreError> {
    match config["count"].as_u64() {
        Some(n @ 1..=4) if config.as_object().is_some_and(|o| o.len() == 1) => Ok(n as usize),
        _ => Err(CoreError::new(
            "dictionary-count",
            "expected count from 1 through 4",
        )),
    }
}

fn combine(inputs: &Inputs, n: usize) -> Result<OutputValue, CoreError> {
    // The runtime materializes disconnected optional ports as NoOutput.
    // Only ports beyond the declared arity may be omitted in a direct call.
    if inputs.iter().any(|(id, value)| {
        !(PORTS[..n].contains(&id.as_str())
            || PORTS[n..].contains(&id.as_str()) && matches!(value, OutputValue::NoOutput))
    }) {
        return Err(invalid());
    }
    let mut seen = BTreeSet::new();
    let mut options = Vec::new();
    let mut miss = None;
    let mut absent = 0;
    for port in &PORTS[..n] {
        let packet = match inputs.get(*port) {
            Some(OutputValue::Data(p)) => p,
            Some(OutputValue::NoOutput) => {
                absent += 1;
                continue;
            }
            None => return Err(invalid()),
        };
        packet.validate().map_err(|_| invalid())?;
        let Candidate::Choice { options: rows } = &packet.root else {
            return Err(invalid());
        };
        if !(1..=LIMIT).contains(&rows.len()) {
            return Err(invalid());
        }
        for row in rows {
            let Candidate::Text { text, meta: None } = &row.value else {
                return Err(invalid());
            };
            if row.score.is_none() {
                if rows.len() != 1 || miss.is_some_and(|old| old != text) {
                    return Err(invalid());
                }
                miss = Some(text);
            } else if text.is_empty() {
                return Err(invalid());
            } else if options.len() < LIMIT && seen.insert(text) {
                options.push(ChoiceOption {
                    value: Candidate::Text {
                        text: text.clone(),
                        meta: None,
                    },
                    score: row.score,
                });
            }
        }
    }
    if absent == n {
        return Ok(OutputValue::NoOutput);
    }
    if absent != 0 {
        return Err(invalid());
    }
    if options.is_empty() {
        options.push(ChoiceOption {
            value: Candidate::Text {
                text: miss.ok_or_else(invalid)?.clone(),
                meta: None,
            },
            score: None,
        });
    }
    let result = Packet::new(Candidate::Choice { options });
    result.validate().map_err(|_| invalid())?;
    Ok(OutputValue::Data(Arc::new(result)))
}

impl ServiceNode for Merge {
    fn definition(&self) -> NodeDefinition {
        let choice = |id| {
            Port::packet(id)
                .with_language("ja")
                .with_root(RootConstraint::Choice)
        };
        let mut def = NodeDefinition::new(
            "experimental.dictionary-exact-merge",
            1,
            PORTS.map(|id| InputPort::optional(choice(id))).into(),
            vec![choice("out")],
        );
        def.config_schema = json!({"type":"object","properties":{"count":{"type":"integer","minimum":1,"maximum":4}},"required":["count"],"additionalProperties":false});
        def.default_config = json!({"count":2});
        def
    }
    fn validate_config(&self, config: &Value) -> Result<(), CoreError> {
        count(config).map(|_| ())
    }
    fn execute(
        &self,
        config: &Value,
        inputs: &Inputs,
        _: ServiceContext<'_>,
    ) -> Result<ServiceStep, CoreError> {
        Ok(ServiceStep::Outputs(
            [("out".into(), combine(inputs, count(config)?)?)].into(),
        ))
    }
}
diy_ime2_nodes::export_service_guest!(Merge);

#[cfg(test)]
mod tests;
