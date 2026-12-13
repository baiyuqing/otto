use std::io::{Read, Write};

use super::{framing::*, *};

const SESSION: &str = "0123456789abcdef0123456789abcdef";
const WORKSPACE: &str = "synthetic-workspace";
const BODY_A: &[u8] = br#"{"role":"user","content":"synthetic-private-marker-1729"}"#;
const BODY_B: &[u8] = br#"{"role":"assistant","content":"synthetic-secret-response-2718"}"#;

fn key() -> SessionKey {
    SessionKey::from_slice(&[0x37; 32]).unwrap()
}

fn context() -> Context {
    Context::new(SESSION, WORKSPACE, StreamPurpose::Transcript).unwrap()
}

fn append(writer: &mut Writer<'_>, bytes: &mut Vec<u8>, body: &[u8]) {
    let pending = writer.prepare_record(body).unwrap();
    bytes.extend_from_slice(pending.as_bytes());
    pending.commit();
}

fn container(key: &SessionKey, context: Context, bodies: &[&[u8]]) -> Vec<u8> {
    let mut writer = Writer::new(key, context);
    let pending = writer.prepare_header().unwrap();
    let mut out = pending.as_bytes().to_vec();
    pending.commit();
    for body in bodies {
        append(&mut writer, &mut out, body);
    }
    out
}

fn complete<'key>(key: &'key SessionKey, bytes: &[u8]) -> VerifiedContainer<'key> {
    match verify(key, &context(), bytes).unwrap() {
        Verification::Complete(value) => value,
        Verification::IncompleteTail(_) => panic!("expected a complete authenticated container"),
    }
}

fn frame_offsets(bytes: &[u8]) -> Vec<usize> {
    let mut offsets = Vec::new();
    let mut at = FILE_PREFIX.len();
    while at < bytes.len() {
        offsets.push(at);
        let len = u32::from_be_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        at += FRAME_BYTES + len + TAG_BYTES;
    }
    offsets
}

#[test]
fn vetted_xchacha_dependency_matches_independent_published_known_answer() {
    // draft-arciszewski-xchacha-03 Appendix A.1, also carried by the pinned
    // RustCrypto 0.10.1 tests. This pins the algorithm, NOT our draft framing.
    let key_bytes: Vec<u8> = (0x80..=0x9f).collect();
    let nonce: Vec<u8> = (0x40..=0x57).collect();
    let associated = [
        0x50, 0x51, 0x52, 0x53, 0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7,
    ];
    let mut plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.".to_vec();
    let cipher = XChaCha20Poly1305::new_from_slice(&key_bytes).unwrap();
    let tag = cipher
        .encrypt_in_place_detached(XNonce::from_slice(&nonce), &associated, &mut plaintext)
        .unwrap();
    let expected_ciphertext = [
        0xbd, 0x6d, 0x17, 0x9d, 0x3e, 0x83, 0xd4, 0x3b, 0x95, 0x76, 0x57, 0x94, 0x93, 0xc0, 0xe9,
        0x39, 0x57, 0x2a, 0x17, 0x00, 0x25, 0x2b, 0xfa, 0xcc, 0xbe, 0xd2, 0x90, 0x2c, 0x21, 0x39,
        0x6c, 0xbb, 0x73, 0x1c, 0x7f, 0x1b, 0x0b, 0x4a, 0xa6, 0x44, 0x0b, 0xf3, 0xa8, 0x2f, 0x4e,
        0xda, 0x7e, 0x39, 0xae, 0x64, 0xc6, 0x70, 0x8c, 0x54, 0xc2, 0x16, 0xcb, 0x96, 0xb7, 0x2e,
        0x12, 0x13, 0xb4, 0x52, 0x2f, 0x8c, 0x9b, 0xa4, 0x0d, 0xb5, 0xd9, 0x45, 0xb1, 0x1b, 0x69,
        0xb9, 0x82, 0xc1, 0xbb, 0x9e, 0x3f, 0x3f, 0xac, 0x2b, 0xc3, 0x69, 0x48, 0x8f, 0x76, 0xb2,
        0x38, 0x35, 0x65, 0xd3, 0xff, 0xf9, 0x21, 0xf9, 0x66, 0x4c, 0x97, 0x63, 0x7d, 0xa9, 0x76,
        0x88, 0x12, 0xf6, 0x15, 0xc6, 0x8b, 0x13, 0xb5, 0x2e,
    ];
    let expected_tag = [
        0xc0, 0x87, 0x59, 0x24, 0xc1, 0xc7, 0x98, 0x79, 0x47, 0xde, 0xaf, 0xd8, 0x78, 0x0a, 0xcf,
        0x49,
    ];
    assert_eq!(plaintext.as_slice(), expected_ciphertext);
    assert_eq!(tag.as_slice(), expected_tag);
}

#[test]
fn keys_context_and_debug_do_not_disclose_secrets() {
    for length in [0, 1, 31, 33, 64] {
        assert!(matches!(
            SessionKey::from_slice(&vec![7; length]),
            Err(CodecError::InvalidKey)
        ));
    }
    let key = key();
    assert_eq!(format!("{key:?}"), "SessionKey([REDACTED])");
    assert!(SessionKey::generate().is_ok());
    assert!(Context::new("../bad", WORKSPACE, StreamPurpose::Transcript).is_err());
    assert!(Context::new(SESSION, "../bad", StreamPurpose::Transcript).is_err());
    assert!(Context::new(SESSION, "", StreamPurpose::Transcript).is_err());
    assert!(
        Context::new(
            SESSION,
            &"a".repeat(MAX_WORKSPACE_BYTES + 1),
            StreamPurpose::Transcript
        )
        .is_err()
    );
    let bytes = container(&key, context(), &[BODY_A]);
    let verified = complete(&key, &bytes);
    assert_eq!(
        format!("{:?}", verified.records()[0]),
        "PlaintextRecord([REDACTED])"
    );
    assert!(!format!("{verified:?}").contains("synthetic-private-marker"));
    assert!(!format!("{:?}", context()).contains(WORKSPACE));
    fn assert_zeroize_on_drop<T: zeroize::ZeroizeOnDrop>() {}
    assert_zeroize_on_drop::<XChaCha20Poly1305>();
    assert_zeroize_on_drop::<Zeroizing<[u8; 32]>>();
    assert_zeroize_on_drop::<Zeroizing<Vec<u8>>>();
}

#[test]
fn complete_header_is_required_and_bound_to_trusted_attribution() {
    let key = key();
    let bytes = container(&key, context(), &[BODY_A]);
    let wrong_key = SessionKey::from_slice(&[0x38; 32]).unwrap();
    assert!(matches!(
        verify(&wrong_key, &context(), &bytes),
        Err(CodecError::Invalid)
    ));
    for expected in [
        Context::new(
            "1123456789abcdef0123456789abcdef",
            WORKSPACE,
            StreamPurpose::Transcript,
        )
        .unwrap(),
        Context::new(SESSION, "different-workspace", StreamPurpose::Transcript).unwrap(),
        Context::new(SESSION, WORKSPACE, StreamPurpose::Metadata).unwrap(),
    ] {
        assert!(matches!(
            verify(&key, &expected, &bytes),
            Err(CodecError::Invalid)
        ));
    }
    let header_end = frame_offsets(&bytes)[1];
    for end in 0..header_end {
        assert!(verify(&key, &context(), &bytes[..end]).is_err());
    }
    assert!(complete(&key, &bytes[..header_end]).records().is_empty());
    let mut writer = Writer::new(&key, context());
    assert!(matches!(
        writer.prepare_record(BODY_A),
        Err(CodecError::InvalidState)
    ));
    writer.prepare_header().unwrap().commit();
    assert!(matches!(
        writer.prepare_header(),
        Err(CodecError::InvalidState)
    ));
}

#[test]
fn every_single_byte_tamper_in_complete_frame_fails_closed() {
    let key = key();
    let bytes = container(&key, context(), &[BODY_A, BODY_B]);
    let offsets = frame_offsets(&bytes);
    // All meaningful fields: magic/version, frame kind/purpose/reserved bytes,
    // header length, sequence, prior tag, nonce, ciphertext and final tag.
    for at in 0..bytes.len() {
        let mut damaged = bytes.clone();
        damaged[at] ^= 1;
        let result = verify(&key, &context(), &damaged);
        if matches!(at, a if a >= offsets[1] + 4 && a < offsets[1] + 8
            || a >= offsets[2] + 4 && a < offsets[2] + 8)
        {
            // An unauthenticated length may claim a larger final frame: this
            // is indistinguishable from truncation, but NEVER releases it.
            if let Ok(Verification::IncompleteTail(prefix)) = result {
                assert!(prefix.records().len() < 2);
                continue;
            }
        }
        assert!(result.is_err(), "damaged byte {at} unexpectedly accepted");
    }
}

#[test]
fn splice_reorder_duplicate_delete_and_chain_rewrite_are_rejected() {
    let key = key();
    let bytes = container(&key, context(), &[BODY_A, BODY_B]);
    let other = container(&key, context(), &[BODY_A, BODY_B]);
    let at = frame_offsets(&bytes);
    let other_at = frame_offsets(&other);
    let mut cases = Vec::new();
    let mut splice = bytes[..at[2]].to_vec();
    splice.extend_from_slice(&other[other_at[2]..]);
    cases.push(splice);
    let mut reorder = bytes[..at[1]].to_vec();
    reorder.extend_from_slice(&bytes[at[2]..]);
    reorder.extend_from_slice(&bytes[at[1]..at[2]]);
    cases.push(reorder);
    let mut duplicate = bytes[..at[2]].to_vec();
    duplicate.extend_from_slice(&bytes[at[1]..]);
    cases.push(duplicate);
    let mut delete = bytes[..at[1]].to_vec();
    delete.extend_from_slice(&bytes[at[2]..]);
    cases.push(delete);
    let mut rewritten = bytes[..at[1]].to_vec();
    let mut frame = bytes[at[2]..].to_vec();
    frame[SEQUENCE].copy_from_slice(&1u64.to_be_bytes());
    frame[PREVIOUS_TAG].copy_from_slice(&bytes[at[1] - TAG_BYTES..at[1]]);
    rewritten.extend_from_slice(&frame);
    cases.push(rewritten);
    for damaged in cases {
        assert!(matches!(
            verify(&key, &context(), &damaged),
            Err(CodecError::Invalid)
        ));
    }
}

#[test]
fn length_past_eof_in_middle_record_hides_intact_later_record() {
    let key = key();
    let later = b"synthetic intact last record";
    let mut bytes = container(&key, context(), &[BODY_A, BODY_B, later]);
    let offsets = frame_offsets(&bytes);
    let middle = offsets[2];
    assert_eq!(complete(&key, &bytes).records()[2].as_bytes(), later);
    // Change only B's length, leaving the whole of C in the input. The
    // declared frame now extends past EOF but remains within the size limits.
    let claimed_len = u32::try_from(bytes.len() - middle).unwrap();
    bytes[middle + LENGTH.start..middle + LENGTH.end].copy_from_slice(&claimed_len.to_be_bytes());
    let Verification::IncompleteTail(prefix) = verify(&key, &context(), &bytes).unwrap() else {
        panic!("unverified suffix must not yield an appendable history");
    };
    assert_eq!(prefix.verified_bytes(), middle);
    assert_eq!(prefix.records().len(), 1);
    assert_eq!(prefix.records()[0].as_bytes(), BODY_A);
}

#[test]
fn complete_restore_and_explicit_tail_recovery_are_distinct() {
    let key = key();
    let mut bytes = container(&key, context(), &[BODY_A]);
    let (mut writer, history) = complete(&key, &bytes).into_parts();
    assert_eq!(history[0].as_bytes(), BODY_A);
    append(&mut writer, &mut bytes, BODY_B);
    assert_eq!(complete(&key, &bytes).records()[1].as_bytes(), BODY_B);
    let at = frame_offsets(&bytes);
    for end in at[2] + 1..bytes.len() {
        let Verification::IncompleteTail(prefix) = verify(&key, &context(), &bytes[..end]).unwrap()
        else {
            panic!("partial final frame must not yield append state");
        };
        assert_eq!(prefix.verified_bytes(), at[2]);
        assert_eq!(prefix.records().len(), 1);
        assert_eq!(prefix.records()[0].as_bytes(), BODY_A);
    }
    // A whole-frame old prefix is a valid rollback; no anti-rollback promise.
    assert_eq!(complete(&key, &bytes[..at[2]]).records().len(), 1);
    let Verification::IncompleteTail(prefix) =
        verify(&key, &context(), &bytes[..bytes.len() - 1]).unwrap()
    else {
        panic!("expected recoverable authenticated prefix");
    };
    let new_key = SessionKey::from_slice(&[0x39; 32]).unwrap();
    let new_context = Context::new(
        "2123456789abcdef0123456789abcdef",
        WORKSPACE,
        StreamPurpose::Transcript,
    )
    .unwrap();
    let recovered = container(
        &new_key,
        new_context.clone(),
        &[prefix.records()[0].as_bytes()],
    );
    let Verification::Complete(restored) = verify(&new_key, &new_context, &recovered).unwrap()
    else {
        panic!("new session recovery should verify");
    };
    assert_eq!(restored.records().len(), 1);
    assert!(verify(&key, &context(), &recovered).is_err());
}

#[test]
fn a_verified_prefix_appends_after_its_last_frame() {
    let key = key();
    let bytes = container(&key, context(), &[BODY_A, BODY_B]);
    let at = frame_offsets(&bytes);
    let Verification::IncompleteTail(prefix) =
        verify(&key, &context(), &bytes[..bytes.len() - 1]).unwrap()
    else {
        panic!("expected a verified prefix");
    };
    let (mut writer, records) = prefix.into_parts();
    assert_eq!(records.len(), 1);
    assert_eq!(writer.committed_bytes(), at[2]);
    let mut truncated = bytes[..at[2]].to_vec();
    append(
        &mut writer,
        &mut truncated,
        b"synthetic record after the prefix",
    );
    let restored = complete(&key, &truncated);
    assert_eq!(restored.records().len(), 2);
    assert_eq!(
        restored.records()[1].as_bytes(),
        b"synthetic record after the prefix"
    );
}

#[test]
fn caps_are_enforced_before_untrusted_allocation_or_state_change() {
    let key = key();
    let mut writer = Writer::new(&key, context());
    writer.prepare_header().unwrap().commit();
    let before = writer.state;
    assert!(matches!(
        writer.prepare_record(&vec![1; MAX_RECORD_BYTES + 1]),
        Err(CodecError::LimitExceeded)
    ));
    assert_eq!(writer.state, before);
    let WriterState::Appending(mut chain) = before else {
        panic!("header must grant append permission");
    };
    chain.bytes = MAX_CONTAINER_BYTES;
    writer.state = WriterState::Appending(chain);
    assert!(matches!(
        writer.prepare_record(b""),
        Err(CodecError::LimitExceeded)
    ));
    writer.state = before;
    assert!(
        writer.prepare_record(BODY_A).is_ok(),
        "pre-I/O rejection must remain retryable"
    );
    assert!(matches!(
        verify(&key, &context(), &vec![0; MAX_CONTAINER_BYTES + 1]),
        Err(CodecError::LimitExceeded)
    ));
    let mut bytes = container(&key, context(), &[BODY_A]);
    let at = frame_offsets(&bytes)[1];
    bytes[at + 4..at + 8].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(matches!(
        verify(&key, &context(), &bytes),
        Err(CodecError::LimitExceeded)
    ));
    let bytes = container(&key, context(), &[&vec![7; MAX_RECORD_BYTES]]);
    assert_eq!(
        complete(&key, &bytes).records()[0].as_bytes().len(),
        MAX_RECORD_BYTES
    );
}

#[test]
fn aborted_write_and_rng_failure_never_advance_state_and_retry_uses_fresh_os_nonce() {
    let key = key();
    let mut writer = Writer::new(&key, context());
    let first = writer.prepare_header().unwrap().as_bytes().to_vec();
    assert_eq!(writer.committed_bytes(), 0);
    let second = writer.prepare_header().unwrap().as_bytes().to_vec();
    assert_ne!(
        &first[FILE_PREFIX.len() + NONCE.start..FILE_PREFIX.len() + NONCE.end],
        &second[FILE_PREFIX.len() + NONCE.start..FILE_PREFIX.len() + NONCE.end]
    );
    assert_eq!(writer.state, WriterState::AwaitingHeader);
    writer.prepare_header().unwrap().commit();
    assert!(matches!(writer.state, WriterState::Appending(_)));
    let before = writer.state;
    let failure = || Err(CodecError::RandomUnavailable);
    assert!(matches!(
        writer.prepare_with_nonce(BODY_A, failure),
        Err(CodecError::RandomUnavailable)
    ));
    assert_eq!(writer.state, before);
    let first = writer.prepare_record(BODY_A).unwrap().as_bytes().to_vec();
    assert_eq!(writer.state, before);
    let pending = writer.prepare_record(BODY_A).unwrap();
    assert_ne!(&first[NONCE], &pending.as_bytes()[NONCE]);
    pending.commit();
    assert_eq!(writer.committed_records(), 1);
}

#[test]
fn malformed_partial_prefix_is_invalid_not_tail_and_error_debug_contains_no_body() {
    let key = key();
    let bytes = container(&key, context(), &[BODY_A, BODY_B]);
    let at = frame_offsets(&bytes)[2];
    for field in [0, 1, 2, 3, 8, 15, 16, 31] {
        let mut damaged = bytes[..at + field + 1].to_vec();
        damaged[at + field] ^= 1;
        let error = verify(&key, &context(), &damaged).unwrap_err();
        assert_eq!(error, CodecError::Invalid);
        assert!(!format!("{error:?} {error}").contains("synthetic-private-marker"));
    }
    for length in 0..1024 {
        let noise: Vec<u8> = (0..length)
            .map(|n| ((n * 17 + length) % 256) as u8)
            .collect();
        assert!(verify(&key, &context(), &noise).is_err());
    }
}

#[test]
fn offline_synthetic_file_roundtrip_reopens_without_plaintext_or_tamper_release() {
    // Deterministic fixture nonces are TEST ONLY and unique under this synthetic
    // key within the fixture. Production always calls getrandom, no injection.
    fn fixture_nonce() -> Result<[u8; NONCE_BYTES], CodecError> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut out = [0; NONCE_BYTES];
        out[..8].copy_from_slice(
            &NEXT
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                .to_be_bytes(),
        );
        Ok(out)
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("synthetic.encrypted-draft");
    {
        let key = SessionKey::from_slice(&[0x91; 32]).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .unwrap();
        let mut writer = Writer::new(&key, context());
        let header = Zeroizing::new(header_plaintext(&context()));
        for body in [header.as_slice(), BODY_A, BODY_B] {
            let pending = writer.prepare_with_nonce(body, fixture_nonce).unwrap();
            file.write_all(pending.as_bytes()).unwrap();
            file.sync_all().unwrap();
            pending.commit();
        }
    }
    let mut disk = Vec::new();
    std::fs::File::open(&path)
        .unwrap()
        .read_to_end(&mut disk)
        .unwrap();
    for sensitive in [BODY_A, BODY_B, WORKSPACE.as_bytes(), SESSION.as_bytes()] {
        assert!(
            !disk
                .windows(sensitive.len())
                .any(|window| window == sensitive)
        );
    }
    // Import afresh after the original key, writer and file have all dropped.
    let key = SessionKey::from_slice(&[0x91; 32]).unwrap();
    let (mut resumed, records) = complete(&key, &disk).into_parts();
    assert_eq!(records[0].as_bytes(), BODY_A);
    assert_eq!(records[1].as_bytes(), BODY_B);
    {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let pending = resumed
            .prepare_with_nonce(b"synthetic-reopened", fixture_nonce)
            .unwrap();
        file.write_all(pending.as_bytes()).unwrap();
        file.sync_all().unwrap();
        pending.commit();
    }
    drop(resumed);
    let reopened = std::fs::read(&path).unwrap();
    assert_eq!(complete(&key, &reopened).records().len(), 3);
    let mut damaged = reopened.clone();
    *damaged.last_mut().unwrap() ^= 1;
    std::fs::write(&path, &damaged).unwrap(); // ciphertext-only mutation
    assert!(matches!(
        verify(&key, &context(), &std::fs::read(&path).unwrap()),
        Err(CodecError::Invalid)
    ));
    assert_eq!(
        format!("{:?}", verify(&key, &context(), &damaged).unwrap_err()),
        "Invalid"
    );
    // Failed verification neither repairs the original nor writes any cache.
    assert_eq!(std::fs::read(&path).unwrap(), damaged);
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[test]
fn record_count_is_bounded_only_by_the_container_size() {
    // The earlier draft stopped at 4096 records.
    let key = key();
    let bodies: Vec<Vec<u8>> = (0..5000u32).map(|n| n.to_be_bytes().to_vec()).collect();
    let refs: Vec<&[u8]> = bodies.iter().map(Vec::as_slice).collect();
    let mut bytes = container(&key, context(), &refs);
    let (mut writer, records) = complete(&key, &bytes).into_parts();
    assert_eq!(records.len(), 5000);
    assert_eq!(records[4999].as_bytes(), 4999u32.to_be_bytes());
    // The recovered writer continues the chain past the old cap.
    append(&mut writer, &mut bytes, BODY_A);
    let records = complete(&key, &bytes).into_parts().1;
    assert_eq!(records.len(), 5001);
    assert_eq!(records[5000].as_bytes(), BODY_A);
}
