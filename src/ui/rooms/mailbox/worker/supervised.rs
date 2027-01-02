//! One reviewed, recipient-only operation. The desktop executor schedules
//! the grant; only this thread owns the lease, database and network future.
use super::*;
use tokio::time::{Instant, sleep_until};

#[cfg(test)]
mod tests;

pub(super) struct ReceiveJob {
    pub(super) scope: Scope,
    pub(super) invitation: handoff::Invitation,
    pub(super) runtime: Handle,
    pub(super) stop: watch::Receiver<bool>,
    pub(super) deadline: Instant,
    pub(super) reply: SyncSender<Event>,
}

impl Worker {
    pub(super) fn supervised(&mut self, rt: &Runtime, job: ReceiveJob) {
        let ReceiveJob {
            scope,
            invitation,
            runtime,
            mut stop,
            deadline,
            reply,
        } = job;
        let result = rt.block_on(self.receive_once(
            scope,
            invitation,
            &runtime,
            &mut stop,
            deadline,
            async |ep: &mut Store, invite: &handoff::Invitation| {
                ep.receive_at(&invite.text, invite.address).await
            },
        ));
        if matches!(result, Err(Event::Reconcile)) {
            self.blocked = true;
        }
        let installed = result.is_ok();
        if (*stop.borrow() || reply.try_send(result.unwrap_or_else(|e| e)).is_err()) && installed {
            // A lost result cannot authorize a follow-up operation.
            self.current = None;
        }
    }

    async fn receive_once(
        &mut self,
        scope: Scope,
        invitation: handoff::Invitation,
        runtime: &Handle,
        stop: &mut watch::Receiver<bool>,
        deadline: Instant,
        receive: impl std::ops::AsyncFnOnce(&mut Store, &handoff::Invitation) -> Result<Delivery, Error>,
    ) -> ResultOf<Event> {
        if self.blocked {
            return Err(Event::Reconcile);
        }
        if *stop.borrow()
            || Instant::now() >= deadline
            || self.current != Some(Grant::Manage(scope))
            || scope.route != self.profile.route
        {
            return Err(Event::Changed);
        }
        let revision = self.revision.ok_or(Event::Changed)?;
        let grant = sync::Current::new(
            self.profile.route.desktop,
            scope,
            revision,
            Call::PeekAndAccept,
        )
        .ok_or(Event::Changed)?;
        // Charge the original code against the same ledger as manual calls.
        // No call to Host::take_invitation and no fallback to the panel slot.
        let invitation = self.consume(invitation)?;
        let mut ep = self.open()?;
        if ep.state().map_err(local)? != State::Published {
            return Err(Event::Changed);
        }
        if ep.receipt_ids().map_err(local)?.len() >= ITEMS {
            return Err(Event::Full);
        }
        let (supervisor, request) =
            sync::begin(runtime, scope, grant, invitation, stop, deadline).await?;
        let sync::Request {
            intent,
            invitation,
            revision: selected,
            attempt,
            cancel,
            reply,
        } = request;
        // Recheck after the async handoff. No other job may run between
        // consuming this exact Manage grant and reconciling the endpoint.
        if !matches!(intent, Intent::Once(s, Call::PeekAndAccept) if s == scope)
            || selected != revision
            || attempt.binding() != grant.binding()
            || self.current.take() != Some(Grant::Manage(scope))
        {
            return Err(Event::Changed);
        }
        if self.host.retained(&self.profile) != Some(revision)
            || ep.revision() != revision
            || self.revision != Some(revision)
        {
            return Err(Event::Reconcile);
        }
        ep.verify_route(
            &self.profile.local,
            &self.profile.peer,
            &self.profile.service,
        )
        .map_err(local)?;
        let deadline = deadline.min(attempt.deadline());
        let mut changes = supervisor.subscribe();
        if *stop.borrow()
            || !attempt.is_current()
            || !matches!(cancel.try_recv(), Err(TryRecvError::Empty))
        {
            return Err(Event::Changed);
        }
        // The supervisor is already Running; any subsequent transition
        // before our completion revokes this specific network operation.
        let received = tokio::select! {
            biased;
            _ = stop.changed() => Err(Event::Uncertain),
            _ = changes.changed() => Err(Event::Uncertain),
            _ = sleep_until(deadline) => Err(Event::Uncertain),
            result = receive(&mut ep, &invitation) => result.map_err(|e| match e {
                Error::Local(f) => local(f),
                _ => Event::Uncertain,
            }),
        };
        // Synchronous commits can finish concurrently with revocation.
        // Always reconcile them before this lease is reused, even on error.
        let result = self.reconcile(&ep).and(received).and_then(|delivery| {
            let status = match delivery {
                Delivery::Empty => Receive::NoHead,
                Delivery::Accepted(id) | Delivery::Recovered(id) => Receive::AckUncertain(id),
            };
            self.snapshot(&mut ep, Outgoing::Uncertain, Some(status))
        });
        let completion = match &result {
            Ok(_) => sync::Completion::Finished,
            Err(Event::Uncertain | Event::Reconcile) => sync::Completion::Uncertain,
            Err(_) => sync::Completion::Refused,
        };
        let finished = supervisor.finish(reply, completion, stop, deadline).await;
        let snapshot = result?;
        if !finished || *stop.borrow() || Instant::now() >= deadline {
            return Err(Event::Uncertain);
        }
        self.current = Some(Grant::Manage(snapshot.scope));
        Ok(Event::Loaded(Box::new(snapshot)))
    }
}
