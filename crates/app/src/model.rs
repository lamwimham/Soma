use agent_core::model::{
    ModelContext, ModelProvider, ModelProviderError, ModelRequest, ModelRequestIssue, ModelResponse,
};

/// 在调用供应商前校验通用输入。宿主须在进入用例前建立身份并授权出站操作。
pub async fn generate_reply(
    provider: &dyn ModelProvider,
    context: &ModelContext,
    request: &ModelRequest,
) -> Result<ModelResponse, ModelProviderError> {
    if request.messages.is_empty() {
        return Err(ModelProviderError::InvalidRequest(
            ModelRequestIssue::MissingMessages,
        ));
    }
    if let Some(index) = request
        .messages
        .iter()
        .position(|message| message.text.trim().is_empty())
    {
        return Err(ModelProviderError::InvalidRequest(
            ModelRequestIssue::EmptyMessage { index },
        ));
    }

    provider.generate(context, request).await
}
