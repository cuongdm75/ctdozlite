use rusqlite::Connection;
use zalo_rust::chat::{ChatMessage, Thread};
use zalo_rust::store::{MessageStore, SearchFilter, StoredMessage, StoredThread};

#[test]
fn search_messages_filtered_supports_vn_diacritics_filters_and_context() {
    let mut store = MessageStore::open(":memory:").unwrap();
    store
        .upsert_thread(&StoredThread {
            thread_id: "t1".into(),
            name: "Nhóm Dự Án".into(),
            is_group: true,
            last_ts: 4000,
            ..Default::default()
        })
        .unwrap();
    store
        .upsert_thread(&StoredThread {
            thread_id: "t2".into(),
            name: "Khách Hàng".into(),
            is_group: false,
            last_ts: 5000,
            ..Default::default()
        })
        .unwrap();

    let seed = [
        (
            "m1",
            "t1",
            "u1",
            "Nguyễn Anh",
            "Chào mọi người",
            "chat.text",
            1000,
            false,
            "{}",
        ),
        (
            "m2",
            "t1",
            "u2",
            "Trần Bình",
            "Đây là báo cáo tiến độ tuần 1",
            "chat.text",
            2000,
            false,
            "{}",
        ),
        (
            "m3",
            "t1",
            "0",
            "Tôi",
            "Đã nhận, cảm ơn Bình",
            "chat.text",
            3000,
            true,
            "{}",
        ),
        (
            "m4",
            "t1",
            "u1",
            "Nguyễn Anh",
            "[Tập tin] hop_dong_chinh_thuc.pdf",
            "chat.file",
            4000,
            false,
            r#"{"href":"https://cdn.example.invalid/hop_dong_chinh_thuc.pdf","title":"hop_dong_chinh_thuc.pdf"}"#,
        ),
        (
            "m5",
            "t2",
            "u3",
            "Lê Cường",
            "Báo cáo tiến độ tháng 5 gửi riêng",
            "chat.text",
            5000,
            false,
            "{}",
        ),
    ];

    for (id, tid, sid, sname, txt, mt, ts, out, raw) in seed {
        store
            .upsert_message(&StoredMessage {
                msg_id: id.into(),
                thread_id: tid.into(),
                sender_id: sid.into(),
                sender_name: sname.into(),
                text: txt.into(),
                msg_type: mt.into(),
                ts,
                is_outgoing: out,
                raw_json: raw.into(),
            })
            .unwrap();
    }

    let hits = store
        .search_messages_filtered(&SearchFilter {
            query: "bao cao tien do".into(),
            thread_id: Some("t1".into()),
            diacritic_insensitive: true,
            context_before: 1,
            context_after: 1,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message.msg_id, "m2");
    assert_eq!(hits[0].context_before.len(), 1);
    assert_eq!(hits[0].context_before[0].msg_id, "m1");
    assert_eq!(hits[0].context_after.len(), 1);
    assert_eq!(hits[0].context_after[0].msg_id, "m3");

    let file_hits = store
        .search_messages_filtered(&SearchFilter {
            query: "hop_dong".into(),
            sender: Some("Nguyen Anh".into()),
            msg_type: Some("file".into()),
            is_outgoing: Some(false),
            from_ts: Some(3500),
            to_ts: Some(4500),
            diacritic_insensitive: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(file_hits.len(), 1);
    assert_eq!(file_hits[0].message.msg_id, "m4");

    let window_all = store.messages_for_window("t1", None, None, 10).unwrap();
    let ids: Vec<&str> = window_all.iter().map(|m| m.msg_id.as_str()).collect();
    assert_eq!(ids, vec!["m1", "m2", "m3", "m4"]);

    let before_3k = store
        .messages_for_window("t1", Some(3000), None, 10)
        .unwrap();
    assert_eq!(
        before_3k
            .iter()
            .map(|m| m.msg_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m1", "m2"]
    );
}

#[test]
fn list_attachments_and_wal_file_mode_work() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ctdozlite-wal-test-{nonce}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db_file = dir.join("wal_history.db");

    {
        let mut store = MessageStore::open(db_file.to_str().unwrap()).unwrap();
        let inspect = Connection::open(&db_file).unwrap();
        let mode: String = inspect
            .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");

        store
            .upsert_thread(&StoredThread {
                thread_id: "att_t1".into(),
                name: "Tệp Tin".into(),
                is_group: false,
                last_ts: 300,
                ..Default::default()
            })
            .unwrap();
        store
            .upsert_message(&StoredMessage {
                msg_id: "img1".into(),
                thread_id: "att_t1".into(),
                sender_id: "u1".into(),
                sender_name: "An".into(),
                text: "[Hình ảnh]".into(),
                msg_type: "chat.photo".into(),
                ts: 100,
                is_outgoing: false,
                raw_json: r#"{"href":"https://cdn.example.invalid/anh_1.png","title":"anh_1.png"}"#
                    .into(),
            })
            .unwrap();
        store
            .upsert_message(&StoredMessage {
                msg_id: "doc1".into(),
                thread_id: "att_t1".into(),
                sender_id: "u1".into(),
                sender_name: "An".into(),
                text: "[Tập tin] bang_gia.xlsx".into(),
                msg_type: "chat.file".into(),
                ts: 200,
                is_outgoing: false,
                raw_json:
                    r#"{"href":"https://cdn.example.invalid/bang_gia.xlsx","title":"bang_gia.xlsx"}"#
                        .into(),
            })
            .unwrap();

        let all_atts = store.list_attachments(Some("att_t1"), None, 10, 0).unwrap();
        assert_eq!(all_atts.len(), 2);

        let file_only = store
            .list_attachments(Some("att_t1"), Some("file"), 10, 0)
            .unwrap();
        assert_eq!(file_only.len(), 1);
        assert_eq!(file_only[0].attachment.file_name, "bang_gia.xlsx");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn messages_for_normalized_and_export_use_indexed_bounds_and_order_mixed_units() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ctdozlite-norm-idx-{nonce}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db_file = dir.join("norm.db");

    {
        let mut store = MessageStore::open(db_file.to_str().unwrap()).unwrap();
        store
            .upsert_thread(&StoredThread {
                thread_id: "t_mix".into(),
                name: "Mixed".into(),
                is_group: false,
                last_ts: 1_750_000_000,
                ..Default::default()
            })
            .unwrap();
        store
            .upsert_message(&StoredMessage {
                msg_id: "m_zero".into(),
                thread_id: "t_mix".into(),
                sender_id: "u1".into(),
                sender_name: "U1".into(),
                text: "zero".into(),
                msg_type: "chat.text".into(),
                ts: 0,
                is_outgoing: false,
                raw_json: "{}".into(),
            })
            .unwrap();
        store
            .upsert_message(&StoredMessage {
                msg_id: "m_old_ms".into(),
                thread_id: "t_mix".into(),
                sender_id: "u1".into(),
                sender_name: "U1".into(),
                text: "old ms".into(),
                msg_type: "chat.text".into(),
                ts: 1_700_000_000_000,
                is_outgoing: false,
                raw_json: "{}".into(),
            })
            .unwrap();
        store
            .upsert_message(&StoredMessage {
                msg_id: "m_mid_sec".into(),
                thread_id: "t_mix".into(),
                sender_id: "u1".into(),
                sender_name: "U1".into(),
                text: "mid sec".into(),
                msg_type: "chat.text".into(),
                ts: 1_720_000_000,
                is_outgoing: false,
                raw_json: "{}".into(),
            })
            .unwrap();
        store
            .upsert_message(&StoredMessage {
                msg_id: "m_new_ms".into(),
                thread_id: "t_mix".into(),
                sender_id: "u1".into(),
                sender_name: "U1".into(),
                text: "new ms".into(),
                msg_type: "chat.text".into(),
                ts: 1_730_000_000_000,
                is_outgoing: false,
                raw_json: "{}".into(),
            })
            .unwrap();
        store
            .upsert_message(&StoredMessage {
                msg_id: "m_newest_sec".into(),
                thread_id: "t_mix".into(),
                sender_id: "u1".into(),
                sender_name: "U1".into(),
                text: "newest sec".into(),
                msg_type: "chat.text".into(),
                ts: 1_750_000_000,
                is_outgoing: false,
                raw_json: "{}".into(),
            })
            .unwrap();

        let top2 = store.messages_for_normalized("t_mix", 2).unwrap();
        assert_eq!(
            top2.iter().map(|m| m.msg_id.as_str()).collect::<Vec<_>>(),
            vec!["m_new_ms", "m_newest_sec"]
        );
        let export3 = store.messages_for_export("t_mix", 3).unwrap();
        assert_eq!(
            export3
                .iter()
                .map(|m| m.msg_id.as_str())
                .collect::<Vec<_>>(),
            vec!["m_mid_sec", "m_new_ms", "m_newest_sec"]
        );

        let inspect = Connection::open(&db_file).unwrap();
        for sql in [
            "EXPLAIN QUERY PLAN SELECT rowid, msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json FROM messages WHERE thread_id = ?1 AND ts >= 10000000000 ORDER BY ts DESC, rowid DESC LIMIT ?2",
            "EXPLAIN QUERY PLAN SELECT rowid, msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json FROM messages WHERE thread_id = ?1 AND ts > 0 AND ts < 10000000000 ORDER BY ts DESC, rowid DESC LIMIT ?2",
            "EXPLAIN QUERY PLAN SELECT rowid, msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json FROM messages WHERE thread_id = ?1 AND ts <= 0 ORDER BY ts DESC, rowid DESC LIMIT ?2",
        ] {
            let mut stmt = inspect.prepare(sql).unwrap();
            let details: Vec<String> = stmt
                .query_map(rusqlite::params!["t_mix", 50i64], |r| r.get::<_, String>(3))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            assert!(
                details.iter().any(|d| d.contains("idx_thread_ts")),
                "expected idx_thread_ts in query plan: {details:?}"
            );
            assert!(
                !details.iter().any(|d| d.contains("TEMP B-TREE")),
                "unexpected TEMP B-TREE sort in query plan: {details:?}"
            );
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hydrate_threads_normalized_preserves_ten_sec_apart_and_distinct_server_ids() {
    let mut store = MessageStore::open(":memory:").unwrap();
    store
        .upsert_thread(&StoredThread {
            thread_id: "u_dup".into(),
            name: "Dup Test".into(),
            is_group: false,
            last_ts: 1_700_000_020,
            ..Default::default()
        })
        .unwrap();
    store
        .upsert_message(&StoredMessage {
            msg_id: "srv_1".into(),
            thread_id: "u_dup".into(),
            sender_id: "u_dup".into(),
            sender_name: "U".into(),
            text: "ping".into(),
            msg_type: "chat.text".into(),
            ts: 1_700_000_000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    store
        .upsert_message(&StoredMessage {
            msg_id: "srv_2".into(),
            thread_id: "u_dup".into(),
            sender_id: "u_dup".into(),
            sender_name: "U".into(),
            text: "ping".into(),
            msg_type: "chat.text".into(),
            ts: 1_700_000_010,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    store
        .upsert_message(&StoredMessage {
            msg_id: "srv_3".into(),
            thread_id: "u_dup".into(),
            sender_id: "u_dup".into(),
            sender_name: "U".into(),
            text: "ping".into(),
            msg_type: "chat.text".into(),
            ts: 1_700_000_011,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();

    let mut threads = vec![Thread {
        id: "u_dup".into(),
        name: "Dup Test".into(),
        is_group: false,
        messages: vec![
            ChatMessage {
                id: "srv_1".into(),
                sender: "U".into(),
                text: "ping".into(),
                ts: 1_700_000_000_000,
                is_outgoing: false,
                ..Default::default()
            },
            ChatMessage {
                id: "out_local_1".into(),
                sender: "Me".into(),
                text: "echo".into(),
                ts: 1_700_000_020_000,
                is_outgoing: true,
                ..Default::default()
            },
        ],
        ..Default::default()
    }];

    store
        .upsert_message(&StoredMessage {
            msg_id: "srv_echo".into(),
            thread_id: "u_dup".into(),
            sender_id: "0".into(),
            sender_name: "Me".into(),
            text: "echo".into(),
            msg_type: "chat.text".into(),
            ts: 1_700_000_021,
            is_outgoing: true,
            raw_json: "{}".into(),
        })
        .unwrap();

    store.hydrate_threads_normalized(&mut threads, 50).unwrap();
    let ids: Vec<&str> = threads[0].messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        ids.iter().filter(|&&id| id == "srv_1").count(),
        1,
        "same server ID replay must still merge: {ids:?}"
    );
    assert!(
        ids.contains(&"srv_2"),
        "10s-apart second-epoch message must not merge: {ids:?}"
    );
    assert!(
        ids.contains(&"srv_3"),
        "distinct server ID must not merge: {ids:?}"
    );
    assert_eq!(
        threads[0]
            .messages
            .iter()
            .filter(|m| m.text == "echo" && m.is_outgoing)
            .count(),
        1,
        "optimistic out_ message must reconcile across sec/ms epochs: {ids:?}"
    );
}

#[test]
fn hydrate_gui_thread_by_key_separates_group_and_direct_with_same_numeric_id() {
    let mut store = MessageStore::open(":memory:").unwrap();
    store
        .upsert_thread(&StoredThread {
            thread_id: "420".into(),
            name: "Direct 420".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
    store
        .upsert_thread(&StoredThread {
            thread_id: "group_420".into(),
            name: "Group 420".into(),
            is_group: true,
            last_ts: 2000,
            ..Default::default()
        })
        .unwrap();
    store
        .upsert_message(&StoredMessage {
            msg_id: "1000420".into(),
            thread_id: "420".into(),
            sender_id: "420".into(),
            sender_name: "Direct".into(),
            text: "secret direct".into(),
            msg_type: "chat.text".into(),
            ts: 1000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    store
        .upsert_message(&StoredMessage {
            msg_id: "2000420".into(),
            thread_id: "group_420".into(),
            sender_id: "u9".into(),
            sender_name: "Member".into(),
            text: "hello group".into(),
            msg_type: "chat.text".into(),
            ts: 2000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();

    let (grp_thread, grp_rows, grp_oldest) =
        store.hydrate_gui_thread_by_key("420", true, 50).unwrap();
    assert_eq!(grp_thread.id, "420");
    assert!(grp_thread.is_group);
    assert_eq!(grp_rows, 1);
    assert_eq!(grp_oldest.as_deref(), Some("2000420"));
    assert_eq!(
        grp_thread
            .messages
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        vec!["2000420"]
    );

    let (dir_thread, dir_rows, dir_oldest) =
        store.hydrate_gui_thread_by_key("420", false, 50).unwrap();
    assert_eq!(dir_thread.id, "420");
    assert!(!dir_thread.is_group);
    assert_eq!(dir_rows, 1);
    assert_eq!(dir_oldest.as_deref(), Some("1000420"));
    assert_eq!(
        dir_thread
            .messages
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        vec!["1000420"]
    );
}
