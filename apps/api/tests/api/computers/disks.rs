//! Giving a stopped computer's freed disk blocks back to the host.

use super::*;

const GIB: u64 = 1 << 30;

async fn listed_disk(app: &TestApp, bot: Uuid, host: u64) -> serde_json::Value {
    let deadline = tokio::time::Instant::now() + common::SETTLE;
    loop {
        let response = app.owner("GET", "/v1/computers", None).await;
        assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
        let computer = response.body["computers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|computer| computer["bot_id"] == bot.to_string())
            .cloned()
            .unwrap();
        if computer["disk_host_bytes"] == host {
            return computer;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "disk never scanned: {computer}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn reclaims(fake: &Fake) -> Vec<String> {
    fake.calls()
        .into_iter()
        .filter(|call| call.starts_with("reclaim"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_computers_freed_blocks_go_back_to_the_host_once_a_day() {
    let db = common::TestDb::migrated().await;
    else_api::db::installation::setup(&db.pool).await.unwrap();
    let fake = Arc::new(Fake::default());
    let manager = Arc::new(ComputerManager::new(
        db.pool.clone(),
        fake.clone(),
        config(3),
    ));
    manager.reconcile_startup().await.unwrap();
    let app = TestApp::builder()
        .db(Arc::new(db))
        .computers(manager.clone())
        .start()
        .await;
    let emptied: Uuid = app.create_bot("Emptied").await.parse().unwrap();
    let running: Uuid = app.create_bot("Running").await.parse().unwrap();
    let full: Uuid = app.create_bot("Full").await.parse().unwrap();
    let (lease, emptied_name) = ready(&manager, emptied, "turn:a").await;
    manager.release(lease).await.unwrap();
    let (_held, running_name) = ready(&manager, running, "turn:b").await;
    let (lease, full_name) = ready(&manager, full, "turn:c").await;
    manager.release(lease).await.unwrap();
    manager.tick(&no_cancel()).await.unwrap();
    assert_eq!(observed(&app, emptied).await, "stopped");
    assert_eq!(observed(&app, running).await, "running");
    assert_eq!(observed(&app, full).await, "stopped");
    {
        let mut disks = fake.disks.lock().unwrap();
        for name in [&emptied_name, &running_name] {
            disks.insert(
                name.clone(),
                DiskBytes {
                    host: 3 * GIB,
                    files: DiskFiles::Counted(100 << 20),
                },
            );
        }
        disks.insert(
            full_name.clone(),
            DiskBytes {
                host: 12 * GIB,
                files: DiskFiles::Counted(10 * GIB),
            },
        );
    }

    let before = listed_disk(&app, emptied, 3 * GIB).await;
    assert_eq!(
        before["disk_used_bytes"],
        100u64 << 20,
        "a stopped computer shows its files, not its host blocks"
    );
    manager.reclaim_disks().await.unwrap();
    assert_eq!(
        reclaims(&fake),
        vec![format!("reclaim {emptied_name}")],
        "only the stopped computer with blocks to give back"
    );

    fake.disks
        .lock()
        .unwrap()
        .get_mut(&emptied_name)
        .unwrap()
        .host = 3 * GIB;
    listed_disk(&app, emptied, 3 * GIB).await;
    manager.reclaim_disks().await.unwrap();
    assert_eq!(reclaims(&fake).len(), 1, "not again within a day");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_near_its_reserve_reclaims_every_stopped_disk_at_once() {
    let db = common::TestDb::migrated().await;
    else_api::db::installation::setup(&db.pool).await.unwrap();
    let fake = Arc::new(Fake::default());
    let manager = Arc::new(ComputerManager::new(
        db.pool.clone(),
        fake.clone(),
        config(5),
    ));
    manager.reconcile_startup().await.unwrap();
    let app = TestApp::builder()
        .db(Arc::new(db))
        .computers(manager.clone())
        .start()
        .await;
    let mut names = HashMap::new();
    for (bot, host, files) in [
        ("Large", 9 * GIB, DiskFiles::Counted(GIB)),
        ("Small", 3 * GIB, DiskFiles::Counted(GIB)),
        ("Medium", 6 * GIB, DiskFiles::Counted(GIB)),
        ("Restored", 7 * GIB, DiskFiles::Restored),
        ("Unread", 20 * GIB, DiskFiles::Unknown),
    ] {
        let id: Uuid = app.create_bot(bot).await.parse().unwrap();
        let (lease, name) = ready(&manager, id, &format!("turn:{bot}")).await;
        manager.release(lease).await.unwrap();
        fake.disks
            .lock()
            .unwrap()
            .insert(name.clone(), DiskBytes { host, files });
        names.insert(bot, (id, name));
    }
    manager.tick(&no_cancel()).await.unwrap();
    for (id, _) in names.values() {
        assert_eq!(observed(&app, *id).await, "stopped");
    }
    listed_disk(&app, names["Small"].0, 3 * GIB).await;
    let reclaim = |bot: &str| format!("reclaim {}", names[bot].1);

    manager.reclaim_disks().await.unwrap();
    assert_eq!(
        reclaims(&fake),
        vec![reclaim("Large")],
        "with room, one a pass"
    );

    *fake.host.lock().unwrap() = Some(else_api::computers::disk::Space {
        free: 50 * GIB,
        total: 400 * GIB,
    });
    manager.reclaim_disks().await.unwrap();
    assert_eq!(
        reclaims(&fake),
        vec![
            reclaim("Large"),
            reclaim("Restored"),
            reclaim("Medium"),
            reclaim("Small")
        ],
        "near the reserve, every other reclaimable disk at once, most to give first; a \
         restored disk is converted, and an unreadable one left alone"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restored_disk_is_converted_only_with_room_for_its_copy() {
    let db = common::TestDb::migrated().await;
    else_api::db::installation::setup(&db.pool).await.unwrap();
    let fake = Arc::new(Fake::default());
    let manager = Arc::new(ComputerManager::new(
        db.pool.clone(),
        fake.clone(),
        config(2),
    ));
    manager.reconcile_startup().await.unwrap();
    let app = TestApp::builder()
        .db(Arc::new(db))
        .computers(manager.clone())
        .start()
        .await;
    let mut names = HashMap::new();
    for (bot, host) in [("Big", 30 * GIB), ("Small", 2 * GIB)] {
        let id: Uuid = app.create_bot(bot).await.parse().unwrap();
        let (lease, name) = ready(&manager, id, &format!("turn:{bot}")).await;
        manager.release(lease).await.unwrap();
        fake.disks.lock().unwrap().insert(
            name.clone(),
            DiskBytes {
                host,
                files: DiskFiles::Restored,
            },
        );
        names.insert(bot, (id, name));
    }
    manager.tick(&no_cancel()).await.unwrap();
    listed_disk(&app, names["Small"].0, 2 * GIB).await;
    *fake.host.lock().unwrap() = Some(else_api::computers::disk::Space {
        free: 20 * GIB,
        total: 400 * GIB,
    });

    manager.reclaim_disks().await.unwrap();
    assert_eq!(
        reclaims(&fake),
        vec![format!("reclaim {}", names["Small"].1)],
        "the larger copy would not fit in 20 GB free"
    );
}
