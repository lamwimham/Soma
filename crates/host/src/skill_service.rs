use super::*;

impl DesktopHost {
    pub fn skill_summaries(&self) -> Vec<SkillMetadata> {
        self.skills
            .read()
            .map(|skills| skills.summaries().to_vec())
            .unwrap_or_default()
    }

    /// 重新发现本地技能目录；刷新后目录与后续请求共用同一份目录。
    pub fn refresh_skills(&self) -> Result<(), HostError> {
        let refreshed = SkillCatalog::discover(self.config.skill_roots.clone())?;
        *self.skills.write().map_err(|_| HostError::InvalidConfig)? = refreshed;
        Ok(())
    }

    /// 按已发现元数据按需读取技能正文；读取时重新校验来源与摘要。
    pub async fn load_skill(
        &self,
        id: &SkillId,
        scope: Option<SkillScope>,
    ) -> Result<LoadedSkill, HostError> {
        let skills = self
            .skills
            .read()
            .map_err(|_| HostError::InvalidConfig)?
            .clone();
        let metadata = skills.resolve(id, scope)?.clone();
        Ok(skills
            .load(&metadata, self.config.loop_config.max_skill_bytes)
            .await?)
    }
}
