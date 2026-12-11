//! Publish proposed changes to the store and its attached approval authorities.
use super::*;
use crate::memory::{CandidateRef, PROJECT_CORRECTION, invalid_request};
use sha2::{Digest, Sha256};

impl Service {
    pub(crate) fn refresh_indexes(&self) -> Result<()> {
        self.ready()?.refresh_indexes()
    }
    pub fn propose(&self, request: &ProposeRequest) -> Result<Vec<Candidate>> {
        if request.metadata.contains_key(PROJECT_CORRECTION) {
            return Err(invalid_request("reserved project memory metadata"));
        }
        self.publish_candidate(&self.checked_candidate(request)?)
    }

    pub(crate) fn propose_project_correction(&self, request: &ProposeRequest) -> Result<Candidate> {
        let mut candidate = self.checked_candidate(request)?;
        let identity = (
            &request.scope,
            &request.source.session_id,
            &request.source.message_ids,
            request.action.as_str(),
            &request.target_id,
            &request.text,
        );
        candidate.id = otto_platform::hex::to_hex(&Sha256::digest(
            serde_json::to_vec(&identity).expect("memory identity serializes"),
        ));
        match self.publish_candidate(&candidate) {
            Ok(_) => Ok(candidate),
            Err(error) if error.is(ErrorKind::Conflict) => self.get_candidate(&CandidateRef {
                scope: request.scope.clone(),
                id: candidate.id,
            }),
            Err(error) => Err(error),
        }
    }

    fn publish_candidate(&self, candidate: &Candidate) -> Result<Vec<Candidate>> {
        let candidates = self.ready()?.propose(std::slice::from_ref(candidate))?;
        if !candidates.is_empty() {
            self.review_available
                .send_modify(|generation| *generation += 1);
        }
        let publishers: Vec<_> = self
            .publishers
            .lock()
            .expect("memory publishers")
            .values()
            .cloned()
            .collect();
        for publish in publishers {
            publish(&candidates)?;
        }
        Ok(candidates)
    }
}
