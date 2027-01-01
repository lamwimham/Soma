use super::*;

impl DesktopHost {
    pub async fn questions(
        &self,
        scope: &ConversationScope,
        include_resolved: bool,
    ) -> Result<Vec<UserQuestion>, HostError> {
        self.ensure_agent(scope)?;
        let now = self.now()?;
        Ok(self
            .store
            .list_questions(scope, include_resolved, now)
            .await?)
    }

    pub async fn question_batches(
        &self,
        scope: &ConversationScope,
    ) -> Result<Vec<QuestionBatch>, HostError> {
        self.ensure_agent(scope)?;
        Ok(self.store.list_batches(scope, self.now()?).await?)
    }

    pub async fn save_question_batch(
        &self,
        scope: &ConversationScope,
        batch_id: agent_core::identity::QuestionBatchId,
        revision: u32,
        answers: BatchAnswers,
    ) -> Result<QuestionBatch, HostError> {
        self.ensure_agent(scope)?;
        Ok(self
            .store
            .save_batch(scope, batch_id, revision, answers, self.now()?)
            .await?)
    }

    async fn scoped_question(
        &self,
        scope: &ConversationScope,
        question_id: QuestionId,
    ) -> Result<UserQuestion, HostError> {
        self.ensure_agent(scope)?;
        let question = self
            .store
            .get_question(&self.config.agent_did, question_id)
            .await?;
        if question.conversation_id != scope.conversation_id {
            return Err(QuestionStoreError::NotFound.into());
        }
        Ok(question)
    }

    pub async fn answer_question(
        &self,
        scope: &ConversationScope,
        question_id: QuestionId,
        answer: QuestionAnswer,
    ) -> Result<UserQuestion, HostError> {
        let _ = self.scoped_question(scope, question_id).await?;
        let now = self.now()?;
        Ok(self
            .store
            .answer_question(&self.config.agent_did, question_id, answer, now)
            .await?)
    }

    pub async fn decline_question(
        &self,
        scope: &ConversationScope,
        question_id: QuestionId,
    ) -> Result<UserQuestion, HostError> {
        let _ = self.scoped_question(scope, question_id).await?;
        let now = self.now()?;
        Ok(self
            .store
            .decline_question(&self.config.agent_did, question_id, now)
            .await?)
    }

    pub async fn cancel_question(
        &self,
        scope: &ConversationScope,
        question_id: QuestionId,
    ) -> Result<UserQuestion, HostError> {
        let _ = self.scoped_question(scope, question_id).await?;
        let now = self.now()?;
        Ok(self
            .store
            .cancel_question(&self.config.agent_did, question_id, now)
            .await?)
    }

    pub async fn cancel_session_questions(
        &self,
        scope: &ConversationScope,
    ) -> Result<usize, HostError> {
        self.ensure_agent(scope)?;
        let now = self.now()?;
        Ok(self.store.cancel_questions_for_scope(scope, now).await?)
    }
}
