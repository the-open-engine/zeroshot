use super::*;

#[test]
fn hosted_list_pagination_preserves_optional_flags_and_target_selection() {
    for target in [None, Some("prod")] {
        let mut arguments = vec!["list"];
        if let Some(target) = target {
            arguments.extend(["--target", target]);
        }
        assert_eq!(
            parse_native_v2_args(args(&arguments)).unwrap(),
            NativeV2CliCommand::List {
                target: target.map(Into::into),
                params: HostedRunListPageParams::default(),
            }
        );
        for cursor in ["opaque_1-Z", "-opaque_1-Z", "-", "--", "--limit"] {
            let mut paged = arguments.clone();
            paged.extend(["--limit", "2", "--cursor", cursor]);
            assert_eq!(
                parse_native_v2_args(args(&paged)).unwrap(),
                NativeV2CliCommand::List {
                    target: target.map(Into::into),
                    params: HostedRunListPageParams {
                        limit: Some(2),
                        cursor: Some(cursor.into())
                    },
                }
            );
        }
    }
    for value in ["0", "51", "4294967296", "-1", "", "1.5"] {
        assert!(parse_native_v2_args(args(&["list", "--limit", value])).is_err());
    }
    for value in ["", "a=", "a+b", "a/b", "é", &"x".repeat(513)] {
        assert!(parse_native_v2_args(args(&["list", "--cursor", value])).is_err());
    }
}
