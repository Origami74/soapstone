mod common;

use std::sync::Arc;
use std::sync::OnceLock;

use async_trait::async_trait;
use common::*;
use soapstone::Error;
use soapstone::blob::{BlobError, BlobFetcher, MemoryBlobs};
use soapstone::config::Limits;
use soapstone::crypto::{BlobHash, NoteKey};
use soapstone::model::*;
use soapstone::validate::ValidationError;

fn tags(list: &[&str]) -> Vec<String> {
    list.iter().map(|t| t.to_string()).collect()
}

#[tokio::test]
async fn post_list_get_delete() {
    let f = Fixture::new();
    let body = f.upload("# Hello");
    let attachment = f.upload("more");
    let mut request = post(BOX, body.clone());
    request.tags = tags(&["design", "human", "design"]);
    request.attachments = vec![attachment.clone()];
    let posted = f.service.note_post(&f.poster, request).await.unwrap();
    assert!(!posted.bidi_warning);

    let page = f.service.note_list(&f.reader, query(BOX)).unwrap();
    assert_eq!(page.next, None);
    let summary = &page.notes[0];
    assert_eq!(summary.id, posted.id);
    assert_eq!(summary.author, f.poster);
    assert_eq!(summary.tags, ["design", "human"]);
    assert_eq!(summary.sha256, body.sha256);
    assert_eq!(summary.size, (7 + 29) + (4 + 29));

    let note = f
        .service
        .note_get(&f.reader, note_ref(BOX, &posted.id))
        .unwrap();
    assert_eq!(note.blob, body);
    assert_eq!(note.attachments, std::slice::from_ref(&attachment));
    assert_eq!(note.author, f.poster);

    let deleted = f
        .service
        .note_delete(&f.poster, note_ref(BOX, &posted.id))
        .unwrap();
    assert_eq!(deleted.blobs, [body.sha256, attachment.sha256]);
    assert!(
        f.service
            .note_list(&f.reader, query(BOX))
            .unwrap()
            .notes
            .is_empty()
    );
    assert!(matches!(
        f.service.note_get(&f.reader, note_ref(BOX, &posted.id)),
        Err(Error::NotFound("note"))
    ));
    // The same blob may be posted again once deleted.
    f.service
        .note_post(&f.poster, post(BOX, body))
        .await
        .unwrap();
}

#[tokio::test]
async fn replies() {
    let f = Fixture::new();
    let parent = f.note(f.owner, "question", &[]).await;
    let mut request = post(BOX, f.upload("answer"));
    request.reply_to = Some(parent.clone());
    let child = f.service.note_post(&f.poster, request).await.unwrap().id;
    let get = |id: &str| f.service.note_get(&f.owner, note_ref(BOX, id)).unwrap();
    assert_eq!(get(&child).reply_to.as_deref(), Some(parent.as_str()));

    f.service
        .note_delete(&f.owner, note_ref(BOX, &parent))
        .unwrap();
    assert_eq!(get(&child).reply_to, None);

    let mut request = post(BOX, f.upload("late"));
    request.reply_to = Some(parent);
    assert!(matches!(
        f.service.note_post(&f.poster, request).await,
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn filtering_and_paging() {
    let f = Fixture::new();
    let mut ids = Vec::new();
    for i in 0..5 {
        let tag = if i % 2 == 0 { "even" } else { "odd" };
        ids.push(f.note(f.poster, &format!("note {i}"), &[tag]).await);
        f.clock.advance(100);
    }
    let list = |q: NoteQuery| f.service.note_list(&f.reader, q).unwrap();
    let ids_of = |page: &NotePage| page.notes.iter().map(|n| n.id.clone()).collect::<Vec<_>>();

    let even = list(NoteQuery {
        tag: Some("even".into()),
        ..query(BOX)
    });
    assert_eq!(ids_of(&even), [&ids[0], &ids[2], &ids[4]].map(Clone::clone));

    let recent = list(NoteQuery {
        since: Some(START + 300),
        ..query(BOX)
    });
    assert_eq!(ids_of(&recent), ids[3..]);

    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let page = list(NoteQuery {
            after,
            limit: Some(2),
            ..query(BOX)
        });
        seen.extend(ids_of(&page));
        // Deleting the last note of a page does not break the next one.
        if seen.len() == 2 {
            f.service
                .note_delete(&f.owner, note_ref(BOX, &seen[1]))
                .unwrap();
        }
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert_eq!(seen, ids);
}

#[tokio::test]
async fn tags_and_descriptions() {
    let f = Fixture::new();
    f.service
        .tag_describe(&f.owner, describe("design", "Cafe\u{301} decisions"))
        .unwrap();
    f.note(f.poster, "a", &["adhoc", "design"]).await;
    f.note(f.owner, "b", &["official"]).await;
    f.service
        .tag_describe(&f.poster, describe("adhoc", "first"))
        .unwrap();

    let list = f.service.tag_list(&f.reader, box_ref(BOX)).unwrap();
    let get = |name: &str| list.iter().find(|t| t.name == name).unwrap();
    let design = get("design");
    assert_eq!(design.description.as_deref(), Some("Caf\u{e9} decisions"));
    assert_eq!(design.described_by, Some(f.owner));
    assert!(design.owner && design.locked);
    let adhoc = get("adhoc");
    assert_eq!(adhoc.described_by, Some(f.poster));
    assert!(!adhoc.owner && !adhoc.locked);
    let official = get("official");
    assert!(official.owner && !official.locked && official.description.is_none());

    // An owner overrides and locks; creation decides the owner mark.
    f.service
        .tag_describe(&f.owner, describe("adhoc", "final"))
        .unwrap();
    assert!(matches!(
        f.service
            .tag_describe(&f.poster, describe("adhoc", "again")),
        Err(Error::Forbidden(_))
    ));
    let list = f.service.tag_list(&f.poster, box_ref(BOX)).unwrap();
    let adhoc = list.iter().find(|t| t.name == "adhoc").unwrap();
    assert!(!adhoc.owner && adhoc.locked);

    for bad in [
        describe("Bad", "x"),
        describe("ok", "<i>x</i>"),
        describe("ok", "a\u{202E}b"),
    ] {
        assert!(matches!(
            f.service.tag_describe(&f.owner, bad),
            Err(Error::Validation(_))
        ));
    }
}

#[tokio::test]
async fn refused_posts_leave_nothing() {
    let f = Fixture::new();
    let good = f.upload("fine");

    let mut wrong_key = post(BOX, good.clone());
    wrong_key.blob.key = NoteKey::generate().unwrap();
    let mut missing = post(BOX, good.clone());
    missing.blob.sha256 = BlobHash::of(b"nowhere");
    let lied_about = BlobHash::of(b"claimed");
    f.blobs.insert_as(lied_about, b"something else".to_vec());
    let mut tampered = post(BOX, good.clone());
    tampered.blob.sha256 = lied_about;
    let html = post(BOX, f.upload("<script>x</script>"));
    let mut bad_attachment = post(BOX, good.clone());
    bad_attachment.tags = tags(&["new-tag"]);
    bad_attachment.attachments = vec![f.upload("nul\0byte")];
    let huge = post(BOX, f.upload(&"a".repeat(256 * 1024 + 1)));
    let mut bad_tag = post(BOX, good.clone());
    bad_tag.tags = tags(&["No Spaces"]);
    let mut many_tags = post(BOX, good.clone());
    many_tags.tags = (0..11).map(|i| format!("t{i}")).collect();
    let mut many_attachments = post(BOX, good.clone());
    many_attachments.attachments = (0..5).map(|i| f.upload(&format!("{i}"))).collect();
    let mut twice = post(BOX, good.clone());
    twice.attachments = vec![good.clone()];

    macro_rules! refused {
        ($request:ident, $error:pat) => {
            let result = f.service.note_post(&f.poster, $request).await;
            assert!(
                matches!(result, Err($error)),
                "{}: {result:?}",
                stringify!($request)
            );
        };
    }
    refused!(wrong_key, Error::Undecryptable);
    refused!(missing, Error::Blob(BlobError::Unavailable));
    refused!(tampered, Error::Blob(BlobError::HashMismatch));
    refused!(html, Error::Validation(ValidationError::RawHtml));
    refused!(
        bad_attachment,
        Error::Validation(ValidationError::ControlCharacter(0))
    );
    refused!(huge, Error::Blob(BlobError::TooLarge));
    refused!(bad_tag, Error::Validation(ValidationError::Name));
    refused!(many_tags, Error::Invalid(_));
    refused!(many_attachments, Error::Invalid(_));
    refused!(twice, Error::Invalid(_));

    assert!(
        f.service
            .note_list(&f.owner, query(BOX))
            .unwrap()
            .notes
            .is_empty()
    );
    assert!(
        f.service
            .tag_list(&f.owner, box_ref(BOX))
            .unwrap()
            .is_empty()
    );

    // And the same blob cannot be posted twice.
    f.service
        .note_post(&f.poster, post(BOX, good.clone()))
        .await
        .unwrap();
    let again = post(BOX, good);
    refused!(again, Error::Conflict(_));
}

#[tokio::test]
async fn bidi_is_flagged() {
    let f = Fixture::new();
    let id = f.note(f.poster, "a \u{202E} b", &[]).await;
    assert!(
        f.service
            .note_get(&f.owner, note_ref(BOX, &id))
            .unwrap()
            .bidi_warning
    );
    assert!(f.service.note_list(&f.owner, query(BOX)).unwrap().notes[0].bidi_warning);
}

/// Revokes the poster while their blob is being fetched.
struct Revoking {
    blobs: Arc<MemoryBlobs>,
    fixture: OnceLock<Arc<Fixture>>,
}

#[async_trait]
impl BlobFetcher for Revoking {
    async fn fetch(&self, hash: &BlobHash, max_len: usize) -> Result<Vec<u8>, BlobError> {
        if let Some(f) = self.fixture.get() {
            f.service
                .acl_set(&f.owner, revoke(BOX, f.poster, Role::Poster))
                .unwrap();
        }
        self.blobs.fetch(hash, max_len).await
    }
}

#[tokio::test]
async fn revocation_during_a_post_wins() {
    let blobs = Arc::new(MemoryBlobs::default());
    let fetcher = Arc::new(Revoking {
        blobs: blobs.clone(),
        fixture: OnceLock::new(),
    });
    let f = Arc::new(Fixture::with_fetcher(
        Limits::default(),
        blobs,
        fetcher.clone(),
    ));
    assert!(fetcher.fixture.set(f.clone()).is_ok());
    let result = f
        .service
        .note_post(&f.poster, post(BOX, f.upload("x")))
        .await;
    assert!(matches!(result, Err(Error::NotFound("box"))), "{result:?}");
    assert!(
        f.service
            .note_list(&f.owner, query(BOX))
            .unwrap()
            .notes
            .is_empty()
    );
}

#[tokio::test]
async fn request_rate_limit() {
    let f = Fixture::with_limits(Limits {
        requests_per_minute: 3,
        ..Limits::default()
    });
    for _ in 0..3 {
        f.service.box_list(&f.reader).unwrap();
    }
    assert!(matches!(
        f.service.box_list(&f.reader),
        Err(Error::RateLimited)
    ));
    f.service.box_list(&f.poster).unwrap();
    // Strangers are turned away anyway and are not tracked.
    for _ in 0..10 {
        assert!(f.service.box_list(&f.stranger).unwrap().is_empty());
    }
    f.clock.advance(60);
    f.service.box_list(&f.reader).unwrap();
}

#[tokio::test]
async fn post_rate_limits() {
    let f = Fixture::with_limits(Limits {
        posts_per_hour_per_poster: 2,
        posts_per_hour_per_box: 3,
        ..Limits::default()
    });
    f.note(f.poster, "1", &[]).await;
    // A failed attempt counts too: it made the server fetch.
    let html = post(BOX, f.upload("<b>"));
    assert!(f.service.note_post(&f.poster, html).await.is_err());
    let next = post(BOX, f.upload("3"));
    assert!(matches!(
        f.service.note_post(&f.poster, next.clone()).await,
        Err(Error::RateLimited)
    ));
    f.note(f.owner, "2", &[]).await;
    f.note(f.owner, "3", &[]).await;
    // Now the box is at its limit, for everyone.
    let more = post(BOX, f.upload("4"));
    assert!(matches!(
        f.service.note_post(&f.owner, more).await,
        Err(Error::RateLimited)
    ));
    f.clock.advance(3600);
    f.service.note_post(&f.poster, next).await.unwrap();
}

async fn quota(limits: Limits) -> (Fixture, soapstone::Result<Posted>) {
    let f = Fixture::with_limits(limits);
    f.note(f.poster, "0123456789", &[]).await;
    let result = f
        .service
        .note_post(&f.poster, post(BOX, f.upload("abcdefghij")))
        .await;
    (f, result)
}

#[tokio::test]
async fn quotas() {
    // Each of these notes is 39 encrypted bytes.
    let per_poster = [
        Limits {
            max_notes_per_poster: 1,
            ..Limits::default()
        },
        Limits {
            max_bytes_per_poster: 77,
            ..Limits::default()
        },
    ];
    for limits in per_poster {
        let (f, result) = quota(limits).await;
        assert!(matches!(result, Err(Error::Quota(_))), "{result:?}");
        f.note(f.owner, "another author", &[]).await;
    }
    let per_box = [
        Limits {
            max_notes_per_box: 1,
            ..Limits::default()
        },
        Limits {
            max_bytes_per_box: 77,
            ..Limits::default()
        },
    ];
    for limits in per_box {
        let (f, result) = quota(limits).await;
        assert!(matches!(result, Err(Error::Quota(_))), "{result:?}");
        let other = post(BOX, f.upload("klmnopqrst"));
        assert!(f.service.note_post(&f.owner, other).await.is_err());
    }
    let (_, result) = quota(Limits {
        max_bytes_per_box: 78,
        max_bytes_per_poster: 78,
        ..Limits::default()
    })
    .await;
    assert!(result.is_ok());
}

#[tokio::test]
async fn tag_and_role_quotas() {
    let f = Fixture::with_limits(Limits {
        max_tags_per_box: 2,
        max_acl_entries: 4,
        ..Limits::default()
    });
    f.note(f.poster, "a", &["one", "two"]).await;
    let mut third = post(BOX, f.upload("b"));
    third.tags = tags(&["three"]);
    assert!(matches!(
        f.service.note_post(&f.poster, third).await,
        Err(Error::Quota(_))
    ));
    assert!(matches!(
        f.service.tag_describe(&f.owner, describe("three", "x")),
        Err(Error::Quota(_))
    ));
    f.note(f.poster, "c", &["one"]).await;

    f.service
        .acl_set(&f.owner, grant(BOX, key(), Role::Reader))
        .unwrap();
    assert!(matches!(
        f.service.acl_set(&f.owner, grant(BOX, key(), Role::Reader)),
        Err(Error::Quota(_))
    ));
}

#[tokio::test]
async fn box_creation() {
    let f = Fixture::new();
    let create = |name: &str| {
        f.service.box_create(
            &f.admin,
            BoxCreate {
                name: name.into(),
                owners: vec![],
            },
        )
    };
    let info = create("inbox-alice").unwrap();
    assert_eq!(info.roles.iter().collect::<Vec<_>>(), [&Role::Owner]);
    assert!(matches!(create("inbox-alice"), Err(Error::Conflict(_))));
    assert!(matches!(create("Bad Name"), Err(Error::Validation(_))));
    assert_eq!(f.service.box_list(&f.admin).unwrap()[0].name, "inbox-alice");
}

#[tokio::test]
async fn changes_are_logged_without_keys() {
    let f = Fixture::new();
    let body = f.upload("secret");
    let id = f
        .service
        .note_post(&f.poster, post(BOX, body.clone()))
        .await
        .unwrap()
        .id;
    f.clock.advance(5);
    f.service.note_delete(&f.owner, note_ref(BOX, &id)).unwrap();
    f.service
        .tag_describe(&f.owner, describe("design", "Decisions"))
        .unwrap();
    f.service
        .acl_set(&f.owner, revoke(BOX, f.reader, Role::Reader))
        .unwrap();
    // A change that changes nothing is not logged.
    f.service
        .acl_set(&f.owner, revoke(BOX, f.reader, Role::Reader))
        .unwrap();

    let log = f.service.audit_log(BOX).unwrap();
    let actions: Vec<&str> = log.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(
        actions,
        [
            "box_create",
            "acl_add",
            "acl_add",
            "acl_add",
            "note_post",
            "note_delete",
            "tag_describe",
            "acl_remove"
        ]
    );
    assert_eq!(log[5].actor, Some(f.owner));
    assert_eq!(log[5].at, START + 5);
    assert!(log.iter().all(|e| !e.detail.contains(&body.key.to_hex())));
}

#[test]
fn requests_deserialize_from_tool_arguments() {
    let hex = "ab".repeat(32);
    let request: NotePost = serde_json::from_value(serde_json::json!({
        "box": "project",
        "blob": { "sha256": hex, "key": hex },
        "tags": ["design"],
    }))
    .unwrap();
    assert_eq!(request.box_name, "project");
    assert!(request.attachments.is_empty() && request.reply_to.is_none());

    let who = key();
    let set: AclSet = serde_json::from_value(serde_json::json!({
        "box": "project",
        "add": [{ "pubkey": who.to_hex(), "role": "poster" }],
    }))
    .unwrap();
    assert_eq!(set.add[0].pubkey, who);
    let acl = Acl {
        owners: vec![who],
        ..Acl::default()
    };
    let json = serde_json::to_value(acl).unwrap();
    assert!(json["owners"][0].as_str().unwrap().starts_with("npub1"));

    assert!(
        serde_json::from_value::<BoxRef>(serde_json::json!({ "box": "a", "extra": 1 })).is_err()
    );
}

#[test]
fn a_change_is_accepted_once_and_only_while_fresh() {
    let f = Fixture::new();
    let accept = |id: &str, at: u64| f.service.accept_change(&f.owner, id, at);
    accept("one", START).unwrap();
    assert!(matches!(accept("one", START), Err(Error::Conflict(_))));
    accept("ahead", START + 60).unwrap();
    assert!(matches!(
        accept("late", START - 601),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        accept("early", START + 121),
        Err(Error::Invalid(_))
    ));
    // Forgotten only once it is too old to be taken anyway.
    f.clock.advance(600);
    assert!(matches!(accept("one", START), Err(Error::Conflict(_))));
    f.clock.advance(1);
    assert!(matches!(accept("one", START), Err(Error::Invalid(_))));
}

/// Whoever uploaded a blob may remove it when their note is deleted, so no
/// second note may rest on it.
#[tokio::test]
async fn a_blob_belongs_to_one_note_in_a_box() {
    let f = Fixture::new();
    let (body, attachment) = (f.upload("body"), f.upload("attached"));
    let mut request = post(BOX, body.clone());
    request.attachments = vec![attachment.clone()];
    f.service.note_post(&f.owner, request).await.unwrap();

    let fresh = f.upload("fresh");
    for (blob, extra) in [
        (attachment.clone(), None),
        (fresh.clone(), Some(body)),
        (fresh, Some(attachment)),
    ] {
        let mut request = post(BOX, blob);
        request.attachments = extra.into_iter().collect();
        assert!(matches!(
            f.service.note_post(&f.poster, request).await,
            Err(Error::Conflict(_))
        ));
    }
}
