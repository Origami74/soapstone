//! Every tool against every role.

mod common;

use common::*;
use nostr::PublicKey;
use soapstone::model::*;
use soapstone::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Outcome {
    Ok,
    Forbidden,
    NotFound,
}
use Outcome::{Forbidden as No, NotFound as Gone, Ok as Yes};

fn outcome<T>(result: Result<T>) -> Outcome {
    match result {
        Ok(_) => Outcome::Ok,
        Err(Error::Forbidden(_)) => Outcome::Forbidden,
        Err(Error::NotFound(_)) => Outcome::NotFound,
        Err(e) => panic!("unexpected error: {e:?}"),
    }
}

const ACTORS: [&str; 6] = [
    "admin",
    "owner",
    "poster",
    "reader",
    "poster+reader",
    "stranger",
];

struct Case {
    fixture: Fixture,
    who: PublicKey,
    /// A note by the owner.
    others: String,
    /// A note by the actor, posted while they had the poster role.
    own: String,
}

async fn case(actor: &str) -> Case {
    let f = Fixture::new();
    let who = match actor {
        "admin" => f.admin,
        "owner" => f.owner,
        "poster" => f.poster,
        "reader" => f.reader,
        "poster+reader" => {
            f.service
                .acl_set(&f.owner, grant(BOX, f.reader, Role::Poster))
                .unwrap();
            f.reader
        }
        _ => f.stranger,
    };
    let others = f.note(f.owner, "by the owner", &[]).await;
    // Posted as a temporary poster, so every actor has a note of their own.
    let has_role = matches!(actor, "owner" | "poster" | "poster+reader");
    if !has_role {
        f.service
            .acl_set(&f.owner, grant(BOX, who, Role::Poster))
            .unwrap();
    }
    let own = f.note(who, "by the actor", &[]).await;
    if !has_role {
        f.service
            .acl_set(&f.owner, revoke(BOX, who, Role::Poster))
            .unwrap();
    }
    f.service
        .tag_describe(&f.owner, describe("locked", "Set by the owner"))
        .unwrap();
    f.service
        .tag_describe(&f.poster, describe("open", "Set by a poster"))
        .unwrap();
    Case {
        fixture: f,
        who,
        others,
        own,
    }
}

/// Expected outcomes in the order of `ACTORS`.
macro_rules! matrix {
    ($name:ident, $expected:expr, |$c:ident| $call:expr) => {
        #[tokio::test]
        async fn $name() {
            for (actor, expected) in ACTORS.into_iter().zip($expected) {
                let $c = case(actor).await;
                assert_eq!(outcome($call), expected, "{actor}");
            }
        }
    };
}

matrix!(box_create, [Yes, No, No, No, No, No], |c| c
    .fixture
    .service
    .box_create(
        &c.who,
        BoxCreate {
            name: "inbox-alice".into(),
            owners: vec![]
        }
    ));

matrix!(tag_list, [Gone, Yes, Yes, Yes, Yes, Gone], |c| c
    .fixture
    .service
    .tag_list(&c.who, box_ref(BOX)));

matrix!(tag_describe_new, [Gone, Yes, Yes, No, Yes, Gone], |c| c
    .fixture
    .service
    .tag_describe(&c.who, describe("new", "text")));

matrix!(
    tag_describe_unlocked,
    [Gone, Yes, Yes, No, Yes, Gone],
    |c| c
        .fixture
        .service
        .tag_describe(&c.who, describe("open", "text"))
);

matrix!(tag_describe_locked, [Gone, Yes, No, No, No, Gone], |c| c
    .fixture
    .service
    .tag_describe(&c.who, describe("locked", "text")));

matrix!(note_post, [Gone, Yes, Yes, No, Yes, Gone], |c| c
    .fixture
    .service
    .note_post(&c.who, post(BOX, c.fixture.upload("new")))
    .await);

matrix!(note_list, [Gone, Yes, No, Yes, Yes, Gone], |c| c
    .fixture
    .service
    .note_list(&c.who, query(BOX)));

matrix!(note_get, [Gone, Yes, No, Yes, Yes, Gone], |c| c
    .fixture
    .service
    .note_get(&c.who, note_ref(BOX, &c.others)));

matrix!(note_get_own, [Gone, Yes, No, Yes, Yes, Gone], |c| c
    .fixture
    .service
    .note_get(&c.who, note_ref(BOX, &c.own)));

matrix!(note_delete_others, [Gone, Yes, No, No, No, Gone], |c| c
    .fixture
    .service
    .note_delete(&c.who, note_ref(BOX, &c.others)));

// The admin, reader and stranger wrote a note but are no longer posters.
matrix!(note_delete_own, [Gone, Yes, Yes, No, Yes, Gone], |c| c
    .fixture
    .service
    .note_delete(&c.who, note_ref(BOX, &c.own)));

matrix!(acl_get, [Gone, Yes, No, Yes, Yes, Gone], |c| c
    .fixture
    .service
    .acl_get(&c.who, box_ref(BOX)));

matrix!(acl_set, [Gone, Yes, No, No, No, Gone], |c| c
    .fixture
    .service
    .acl_set(&c.who, grant(BOX, key(), Role::Reader)));

#[tokio::test]
async fn box_list_shows_only_the_callers_boxes() {
    for (actor, listed) in ACTORS
        .into_iter()
        .zip([false, true, true, true, true, false])
    {
        let c = case(actor).await;
        let boxes = c.fixture.service.box_list(&c.who).unwrap();
        assert_eq!(boxes.len(), usize::from(listed), "{actor}");
    }
}

/// A role in one box gives nothing in another.
#[tokio::test]
async fn boxes_are_isolated() {
    let f = Fixture::new();
    let other = "inbox-alice";
    let alice = key();
    f.service
        .box_create(
            &f.admin,
            BoxCreate {
                name: other.into(),
                owners: vec![alice],
            },
        )
        .unwrap();
    let id = f.note(f.owner, "in project", &[]).await;

    for who in [f.owner, f.poster, f.reader] {
        assert_eq!(
            outcome(f.service.note_list(&who, query(other))),
            Outcome::NotFound
        );
        assert_eq!(
            outcome(f.service.acl_get(&who, box_ref(other))),
            Outcome::NotFound
        );
    }
    // A note id is only valid in its own box.
    assert_eq!(
        outcome(f.service.note_get(&alice, note_ref(other, &id))),
        Outcome::NotFound
    );
    assert_eq!(
        outcome(f.service.note_delete(&alice, note_ref(other, &id))),
        Outcome::NotFound
    );
    assert_eq!(
        outcome(f.service.note_get(&alice, note_ref(BOX, &id))),
        Outcome::NotFound
    );
    let mut reply = post(other, f.upload("reply"));
    reply.reply_to = Some(id);
    assert!(matches!(
        f.service.note_post(&alice, reply).await,
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn a_missing_box_looks_like_a_forbidden_one() {
    let f = Fixture::new();
    for name in [BOX, "nothing"] {
        let error = f
            .service
            .tag_list(&f.stranger, box_ref(name))
            .unwrap_err()
            .to_string();
        assert_eq!(error, "box not found");
    }
}

#[tokio::test]
async fn revocation_takes_effect_at_once() {
    let f = Fixture::new();
    let id = f.note(f.poster, "hello", &[]).await;
    assert!(f.service.note_get(&f.reader, note_ref(BOX, &id)).is_ok());
    f.service
        .acl_set(&f.owner, revoke(BOX, f.reader, Role::Reader))
        .unwrap();
    assert_eq!(
        outcome(f.service.note_get(&f.reader, note_ref(BOX, &id))),
        Outcome::NotFound
    );
    assert!(f.service.box_list(&f.reader).unwrap().is_empty());
    assert!(!f.service.is_known(&f.reader).unwrap());
    assert!(f.service.is_known(&f.admin).unwrap());
}

#[tokio::test]
async fn a_box_keeps_an_owner() {
    let f = Fixture::new();
    let mut request = revoke(BOX, f.owner, Role::Owner);
    request.add.push(AclEntry {
        pubkey: f.stranger,
        role: Role::Reader,
    });
    assert!(matches!(
        f.service.acl_set(&f.owner, request),
        Err(Error::Conflict(_))
    ));
    // Nothing of the refused change happened.
    let acl = f.service.acl_get(&f.owner, box_ref(BOX)).unwrap();
    assert_eq!(acl.owners, [f.owner]);
    assert_eq!(acl.readers, [f.reader]);

    // Handing over in one step works.
    let mut request = revoke(BOX, f.owner, Role::Owner);
    request.add.push(AclEntry {
        pubkey: f.stranger,
        role: Role::Owner,
    });
    assert_eq!(
        f.service.acl_set(&f.owner, request).unwrap().owners,
        [f.stranger]
    );
}
