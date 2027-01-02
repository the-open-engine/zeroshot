use super::*;
use openengine_cluster_testkit::assertions::AssertValue;

#[tokio::test]
async fn each_direction_requires_the_expected_attempt_and_fresh_call() {
    let key = random().assert_value();
    let challenge = random().assert_value();
    let mut command = Vec::new();
    let sent = write(
        &mut command,
        &key,
        Frame::command(challenge),
        &Command::Ready,
    )
    .await
    .assert_value();
    let (op, received) = read::<Command>(&mut command.as_slice(), &key, Frame::command(challenge))
        .await
        .assert_value();
    assert!(matches!(op, Command::Ready));
    assert_eq!(sent, received);
    let stale = Frame::command(random().assert_value());
    assert!(
        read::<Command>(&mut command.as_slice(), &key, stale)
            .await
            .is_err()
    );
    let mut reply = Vec::new();
    write(
        &mut reply,
        &key,
        Frame::reply(challenge, received),
        &Reply::Accepted,
    )
    .await
    .assert_value();
    let (answer, _) = read::<Reply>(&mut reply.as_slice(), &key, Frame::reply(challenge, sent))
        .await
        .assert_value();
    assert!(matches!(answer, Reply::Accepted));
    let another = write(
        &mut Vec::new(),
        &key,
        Frame::command(challenge),
        &Command::Ready,
    )
    .await
    .assert_value();
    for frame in [Frame::command(challenge), Frame::reply(challenge, another)] {
        assert!(
            read::<Reply>(&mut reply.as_slice(), &key, frame)
                .await
                .is_err()
        );
    }
    let wrong_key = random().assert_value();
    assert!(
        read::<Reply>(
            &mut reply.as_slice(),
            &wrong_key,
            Frame::reply(challenge, sent)
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn rejects_invalid_lengths_before_reading_a_body() {
    for n in [0_u32, 8 * 1024 * 1024 + 1, u32::MAX] {
        let bytes = n.to_be_bytes();
        let result =
            read::<Command>(&mut bytes.as_slice(), &[0; 32], Frame::command([0; 32])).await;
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::InvalidData));
    }
}
