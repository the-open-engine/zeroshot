use super::*;

#[test]
fn registered_file_answer_can_be_staged_again_after_release() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let input = root.join("feedback");
    fs::write(&input, b"approved").unwrap();
    let mut bytes = Vec::new();
    crate::native_v2_files::pack(&input, &mut bytes).unwrap();
    let selection = FileSelection {
        address: FileAddress {
            scope: FileScope::Org,
            path: FilePath::new(format!(
                ".zeroshot-staging/{}/1/accepted-{}",
                uuid::Uuid::now_v7(),
                "a".repeat(64)
            ))
            .unwrap(),
        },
        member: FilePath::new("").unwrap(),
    };
    for id in [[1; 32], [2; 32]] {
        let upload = Stage {
            selection: selection.clone(),
            id,
            bytes: bytes.clone(),
            offset: 0,
            total: bytes.len() as u64,
        };
        assert!(matches!(upload.accept(&root).unwrap(), Reply::Accepted));
        let files = mount(&root).unwrap();
        let mut read = Vec::new();
        files
            .host
            .download(&access(&files), &selection, &mut read)
            .unwrap();
        assert_eq!(read, bytes);
        crate::native_v2_files::registered::release_answers(
            &files,
            vec![selection.address.clone()],
        );
        assert!(
            files
                .host
                .download(&access(&files), &selection, &mut io::sink())
                .is_err()
        );
    }
}
