//! Diffs and files at an exact commit. The answers are in the form GitHub
//! gave when its public API was asked by hand.

use super::*;

fn diff(body: &'static [u8]) -> Result<Answer, String> {
    let mut answer = answer(
        200,
        &[("content-type", "application/vnd.github.diff; charset=utf-8")],
        &Value::Null,
    );
    answer.body = Bytes::from_static(body);
    Ok(answer)
}

fn file(kind: &str, size: u64, encoding: &str, content: &str) -> Result<Answer, String> {
    Ok(answer(
        200,
        &[],
        &json!({"type": kind, "size": size, "encoding": encoding, "content": content}),
    ))
}

fn missing() -> Result<Answer, String> {
    Ok(answer(404, &[], &json!({"message": "Not Found"})))
}

#[tokio::test]
async fn a_diff_is_of_two_exact_commits() {
    let rig = Rig::new([diff(b"diff --git a/x b/x\n+\xff\n"), diff(b"")]);
    let (base, head) = (commit('b'), commit('a'));
    let read = rig.github.diff(&repository(), &base, &head).await;
    assert_eq!(read, Ok("diff --git a/x b/x\n+\u{fffd}\n".into()));
    let path = format!("/repos/example/project/compare/{base}...{head}");
    assert_eq!(rig.stub.requests(), [Request::Diff { path }]);
    let empty = rig.github.diff(&repository(), &base, &head).await;
    assert_eq!(empty, Ok(String::new()));
    // A name can be another commit tomorrow. GitHub is not asked.
    for (base, head) in [("main", head.as_str()), (base.as_str(), "a-branch")] {
        let refused = rig.github.diff(&repository(), base, head).await;
        assert!(matches!(refused, Err(Failure::NoContent(_))), "{refused:?}");
    }
}

#[tokio::test]
async fn a_diff_that_is_not_there_whole_is_a_failure() {
    let too_long = json!({"message": "Sorry, the diff exceeded the maximum number of lines"});
    let rig = Rig::new([
        missing(),
        Ok(answer(406, &[], &too_long)),
        Ok(answer(
            200,
            &[("content-type", "application/json")],
            &json!({}),
        )),
        Err("the connection was lost".into()),
    ]);
    for code in [
        "github_no_content",
        "github_unexpected",
        "github_unexpected",
        "github_unavailable",
    ] {
        let read = rig
            .github
            .diff(&repository(), &commit('b'), &commit('a'))
            .await;
        assert_eq!(read.map_err(|f| f.code()), Err(code));
    }
}

#[tokio::test]
async fn a_file_is_read_at_an_exact_commit() {
    let rig = Rig::new([
        // In lines, as GitHub sends it.
        file("file", 5, "base64", "aGVs\nbG8=\n"),
        file("file", 0, "base64", ""),
    ]);
    let head = commit('a');
    let name = "src/a b?#%é.rs";
    let read = rig.github.file(&repository(), &head, name).await;
    assert_eq!(read, Ok(b"hello".to_vec()));
    let path = format!("/repos/example/project/contents/src/a%20b%3F%23%25%C3%A9.rs?ref={head}");
    assert_eq!(rig.stub.requests(), [Request::Get { path, etag: None }]);
    let empty = rig.github.file(&repository(), &head, "empty").await;
    assert_eq!(empty, Ok(vec![]));
}

#[tokio::test]
async fn what_is_not_a_whole_file_is_a_failure() {
    let rig = Rig::new([
        missing(),
        Ok(answer(200, &[], &json!([{"type": "file", "name": "x"}]))),
        file("submodule", 0, "base64", ""),
        // One over 1 MB comes without its content.
        file("file", 2_000_000, "none", ""),
        // Less than its size says.
        file("file", 6, "base64", "aGVsbG8="),
        file("file", 5, "base64", "not base64!"),
    ]);
    let (repo, head) = (repository(), commit('a'));
    for code in [
        "github_no_content",
        "github_no_content",
        "github_no_content",
        "github_no_content",
        "github_unexpected",
        "github_unexpected",
    ] {
        let read = rig.github.file(&repo, &head, "x").await;
        assert_eq!(read.map_err(|f| f.code()), Err(code));
    }
    // None of these is asked for.
    for (commit, path) in [
        ("main", "x"),
        (head.as_str(), ""),
        (head.as_str(), "/x"),
        (head.as_str(), "x/"),
        (head.as_str(), "../../issues"),
        (head.as_str(), "a/./b"),
    ] {
        let read = rig.github.file(&repo, commit, path).await;
        assert!(matches!(read, Err(Failure::NoContent(_))), "{path:?}");
    }
}
