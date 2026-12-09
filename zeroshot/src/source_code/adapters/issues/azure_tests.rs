use super::*;

#[test]
fn server_html_preserves_markdown_and_literal_breaks() {
    let base =
        openengine_cluster_protocol::SourceForgeBaseUrl::new("https://ado.example/tfs/Collection")
            .unwrap();
    let api = Api::new(
        &base,
        crate::source_code_provider::adapters::core::network::ForgeNetwork::default(),
    )
    .unwrap();
    let body = "a & b\n\n`<br>`";
    let ops = text_field(&api, "System.History", body);
    assert_eq!(
        ops,
        vec![field(
            "System.History",
            json!("a &amp; b<br><br>`&lt;br&gt;`")
        )]
    );
    assert_eq!(decode_text(ops[0]["value"].as_str().unwrap()), body);
}
