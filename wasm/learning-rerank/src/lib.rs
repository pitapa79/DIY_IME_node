//! 学習による候補の並べ替え `experimental.learning-rerank@1` の独立ゲスト（本体 #416）。
//! 処理は `diy_ime2_nodes::nodes::learning_rerank` と同じ。権限・資源は使わない。
use diy_ime2_nodes::{
    guest::service::{ServiceContext, ServiceNode, ServiceStep},
    node::{CoreError, Inputs, NodeDefinition},
    nodes::learning_rerank,
};
use serde_json::Value;

pub struct Rerank;

impl ServiceNode for Rerank {
    fn definition(&self) -> NodeDefinition {
        learning_rerank::definition()
    }
    fn validate_config(&self, config: &Value) -> Result<(), CoreError> {
        learning_rerank::validate_config(config)
    }
    fn execute(
        &self,
        config: &Value,
        inputs: &Inputs,
        _: ServiceContext<'_>,
    ) -> Result<ServiceStep, CoreError> {
        Ok(ServiceStep::Outputs(learning_rerank::execute(
            inputs, config,
        )?))
    }
}
diy_ime2_nodes::export_service_guest!(Rerank);

#[cfg(test)]
mod tests;
