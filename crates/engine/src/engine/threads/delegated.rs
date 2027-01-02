//! Access at the boundary between two conversations. A direct, interactive
//! choice can have a fallback. A delegated Plan cannot become Ask in an
//! adapter that has no read-only mode.
use super::*;
use talk::Access;

pub(super) fn inherited(agent: Agent, ceiling: Access) -> Result<Access> {
    let Some(profile) = agent.acp() else {
        return Ok(ceiling);
    };
    profile
        .allowed()
        .into_iter()
        .filter(|&level| level <= ceiling)
        .max()
        .with_context(|| {
            format!(
                "{} cannot inherit {ceiling:?} access. Choose another agent.",
                profile.name
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_inherited_access_exists_and_is_at_most_the_callers() {
        for agent in Agent::ALL {
            for ceiling in [Access::Plan, Access::Ask, Access::Edits, Access::Full] {
                let possible = [Access::Full, Access::Edits, Access::Ask, Access::Plan]
                    .into_iter()
                    .find(|&level| {
                        level <= ceiling
                            && agent.acp().is_none_or(|a| a.access(Some(level)).is_some())
                    });
                assert_eq!(
                    inherited(agent, ceiling).ok(),
                    possible,
                    "{} {ceiling:?}",
                    agent.id()
                );
            }
        }
        let grok = Agent::find("grok").unwrap();
        assert!(inherited(grok, Access::Plan).is_err());
    }
}
