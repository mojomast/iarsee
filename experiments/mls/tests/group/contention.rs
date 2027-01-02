mod contention {
    use super::*;

    // The fixture models an explicit decision by a trusted operator. Consume it
    // once, for this inviter, candidate pin and group epoch only.
    struct Approval<'a> {
        group: GroupId,
        epoch: GroupEpoch,
        inviter: LeafNodeIndex,
        candidate: &'a CredentialWithKey,
    }

    fn approve<'a>(group: &MlsGroup, candidate: &'a CredentialWithKey) -> Approval<'a> {
        Approval {
            group: group.group_id().clone(),
            epoch: group.epoch(),
            inviter: group.own_leaf_index(),
            candidate,
        }
    }

    struct Invitation {
        commit: Vec<u8>,
        welcome: MlsMessageOut,
    }

    fn stage(
        inviter: &Device,
        group: &mut MlsGroup,
        candidate: &Device,
        approval: Option<Approval<'_>>,
    ) -> Result<Invitation, &'static str> {
        let approval = approval.ok_or("approval required")?;
        if approval.group != *group.group_id()
            || approval.epoch != group.epoch()
            || approval.inviter != group.own_leaf_index()
            || approval.candidate != &candidate.credential
        {
            return Err("approval does not match");
        }
        // Each attempt gets a fresh KeyPackage, even after a lost race.
        let (commit, welcome, _) = group
            .add_members(
                &inviter.provider,
                &inviter.signer,
                &[candidate.key_package_for(inviter)],
            )
            .unwrap();
        Ok(Invitation {
            commit: commit.to_bytes().unwrap(),
            welcome,
        })
    }

    impl Invitation {
        // Only the winning branch can release a Welcome. A conflict ends this
        // attempt; neither the approval nor the losing proposal is requeued.
        fn submit(
            self,
            log: &mut CommitLog,
            inviter: &Device,
            group: &mut MlsGroup,
            pins: &[&CredentialWithKey],
        ) -> Option<Vec<u8>> {
            if log.accept(&self.commit) {
                group.merge_pending_commit(&inviter.provider).unwrap();
                return Some(self.welcome.to_bytes().unwrap());
            }
            let winner = log.next(group).expect("selected competing Commit");
            assert_ne!(winner, self.commit);
            group
                .clear_pending_commit(inviter.provider.storage())
                .unwrap();
            assert!(group.pending_commit().is_none());
            inviter.apply_commit(group, winner, pins).unwrap();
            None
        }
    }

    #[test]
    fn removal_wins_same_epoch_race_and_invitation_requires_new_approval() {
        let alice = Device::new("alice");
        let bob = Device::new("bob");
        let carol = Device::new("carol");
        let dana = Device::new("dana");
        let (mut a, mut b, mut c) = three_member_group(&alice, &bob, &carol);
        let pins = [&bob.credential, &carol.credential, &dana.credential];
        let mut log = CommitLog::new(&b);
        let delayed = alice.send(&mut a, b"old epoch");

        // Stage both before sequencing either. Fixed submission order makes
        // the race deterministic without scheduling assumptions or sleeps.
        let (remove, _, _) = b
            .remove_members(&bob.provider, &bob.signer, &[a.own_leaf_index()])
            .unwrap();
        let remove = remove.to_bytes().unwrap();
        let approval = approve(&c, &dana.credential);
        let delayed_approval = approve(&c, &dana.credential);
        let invitation = stage(&carol, &mut c, &dana, Some(approval)).unwrap();
        let losing = invitation.commit.clone();
        assert!(b.pending_commit().is_some() && c.pending_commit().is_some());
        assert_eq!(
            protocol_message(&remove).epoch(),
            protocol_message(&losing).epoch()
        );
        assert!(log.accept(&remove));
        b.merge_pending_commit(&bob.provider).unwrap();
        assert!(invitation.submit(&mut log, &carol, &mut c, &pins).is_none());
        assert_eq!(log.commits.len(), 1);
        assert!(!log.accept(&losing));
        assert!(!log.accept(&remove));
        let winner = log.next(&a).unwrap();
        assert_eq!(winner, remove);
        alice.apply_commit(&mut a, winner, &pins).unwrap();
        assert!(!a.is_active());
        assert!(
            a.create_message(&alice.provider, &alice.signer, b"removed")
                .is_err()
        );

        // Check the provider's persisted state too: no leftover pending Add.
        drop(c);
        let mut c = MlsGroup::load(carol.provider.storage(), b.group_id())
            .unwrap()
            .unwrap();
        assert!(c.pending_commit().is_none() && c.pending_proposals().next().is_none());
        assert_eq!(c.members().count(), 2);
        assert_eq!(
            b.members().collect::<Vec<_>>(),
            c.members().collect::<Vec<_>>()
        );
        assert!(b.epoch_authenticator().as_slice() == c.epoch_authenticator().as_slice());
        assert_eq!(
            bob.apply_commit(&mut b, &losing, &pins),
            Err(Rejection::WrongGroupOrEpoch)
        );
        assert_eq!(
            carol.open_application(&mut c, &delayed, &alice.credential),
            Err(Rejection::WrongGroupOrEpoch)
        );
        let between = carol.send(&mut c, b"survivors");
        bob.receive(&mut b, &between, &carol, b"survivors");
        assert!(
            a.process_message(&alice.provider, protocol_message(&between))
                .is_err()
        );

        assert!(matches!(
            stage(&carol, &mut c, &dana, None),
            Err("approval required")
        ));
        assert!(matches!(
            stage(&carol, &mut c, &dana, Some(delayed_approval)),
            Err("approval does not match")
        ));
        assert!(c.pending_commit().is_none() && log.next(&c).is_none());
        let renewed = approve(&c, &dana.credential);
        let retry = stage(&carol, &mut c, &dana, Some(renewed)).unwrap();
        let welcome = retry.submit(&mut log, &carol, &mut c, &pins).unwrap();
        assert_eq!(log.commits.len(), 2);
        let selected = log.next(&b).unwrap();
        bob.apply_commit(&mut b, selected, &pins).unwrap();
        let mut d = dana.join(&welcome, &pins);
        assert_eq!(d.members().count(), 3);
        assert!(
            d.process_message(&dana.provider, protocol_message(&between))
                .is_err()
        );

        // A freshly generated KeyPackage still carries Dana's existing signing key.
        assert!(matches!(
            b.add_members(&bob.provider, &bob.signer, &[dana.key_package_for(&bob)]),
            Err(AddMembersError::CreateCommitError(
                CreateCommitError::ProposalValidationError(
                    ProposalValidationError::DuplicateSignatureKey
                )
            ))
        ));
        assert!(b.pending_commit().is_none());
        let fresh = dana.send(&mut d, b"authorized");
        bob.receive(&mut b, &fresh, &dana, b"authorized");
        carol.receive(&mut c, &fresh, &dana, b"authorized");
        assert!(
            a.process_message(&alice.provider, protocol_message(&fresh))
                .is_err()
        );
    }
}
