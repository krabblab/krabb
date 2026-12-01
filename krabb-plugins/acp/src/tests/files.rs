use crate::*;

fn workspace() -> PathBuf {
    std::env::temp_dir().join("work").join("project")
}

#[tokio::test]
async fn files_reach_the_confined_tools_by_their_real_names() {
    let emitter = krabb_test::host::emitter(crate::hello(), |method, params| {
        assert_eq!(method, "host/tool");

        match params["name"].as_str().unwrap() {
            "file_read" => Ok(json!({"text": "one\ntwo\nthree\n"})),

            "file_write" => {
                assert_eq!(params["args"]["text"], "new");
                Ok(json!({"ok": true}))
            }

            name => Err((-32000, format!("unexpected tool {name}"))),
        }
    })
    .await;

    let path = workspace().join("notes.txt").display().to_string();

    let read = json!({"path": path, "line": 2, "limit": 1});
    let content = filesystem_request("fs/read_text_file", &read, &workspace(), &emitter).await;

    assert_eq!(content.unwrap(), json!({"content": "two\n"}));

    let write = json!({"path": path, "content": "new"});
    let written = filesystem_request("fs/write_text_file", &write, &workspace(), &emitter).await;

    assert_eq!(written.unwrap(), json!({}));
}

#[tokio::test]
async fn a_tool_error_reaches_the_agent() {
    let emitter = krabb_test::host::emitter(crate::hello(), |_, _| {
        Err((-32000, "Krabb approval blocked the tool.".into()))
    })
    .await;

    let path = workspace().join("notes.txt").display().to_string();
    let write = json!({"path": path, "content": "new"});

    let error = filesystem_request("fs/write_text_file", &write, &workspace(), &emitter).await;

    assert!(error.unwrap_err().to_string().contains("approval blocked"));
}
