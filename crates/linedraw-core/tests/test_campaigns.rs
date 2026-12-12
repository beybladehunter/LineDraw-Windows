//! 預設的 10 個測試抽選活動：第一次啟動與升級各加入一次、使用者刪除後不再加回、不重複、同步後仍在、不會自動抽。

mod support;

use linedraw_core::core::ArmRequest;
use linedraw_core::keys::{classify_input, is_valid_key, KeyInput};
use linedraw_core::model::*;
use linedraw_core::protocol::Urls;
use linedraw_core::testcampaigns::{label, STORE, TEST_CAMPAIGNS};
use linedraw_core::testing::demo;
use std::time::Duration;
use support::{Harness, Opts};

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn seeded() -> Harness {
    Harness::virtual_with(Opts { seed_tests: true, ..Default::default() })
}

fn customs(h: &Harness) -> Vec<Campaign> {
    h.core.app_state().campaigns.into_iter().filter(|c| c.source == "custom").collect()
}

fn now_req(key: &str, accts: &[&str]) -> ArmRequest {
    ArmRequest { campaign_key: key.into(), account_ids: accts.iter().map(|s| s.to_string()).collect(), mode: JobMode::Now, fire_at_ms: None }
}

#[test]
fn the_ten_keys_are_well_formed_distinct_and_urls_are_short_links() {
    assert_eq!(TEST_CAMPAIGNS.len(), 10);
    let hosts = Urls::default().link_hosts;
    let mut keys = std::collections::HashSet::new();
    let mut urls = std::collections::HashSet::new();
    for (url, key) in TEST_CAMPAIGNS {
        assert!(is_valid_key(key), "{key}");
        assert_eq!(key.len(), 26, "{key}");
        assert!(key.starts_with("01M") && key.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()), "{key}");
        assert!(matches!(classify_input(url, &hosts).unwrap(), KeyInput::Short(_)), "{url}");
        assert!(keys.insert(key), "重複的編號 {key}");
        assert!(urls.insert(url), "重複的網址 {url}");
    }
    assert_eq!(label(1), "測試抽選 01");
    assert_eq!(label(10), "測試抽選 10");
    // 規格 §11 的前 5 筆與使用者給的順序一致
    assert_eq!(TEST_CAMPAIGNS[1], ("https://lin.ee/SqIrVmW", "01M8Y3957QHWZRYSZVX8N22TY4"));
    assert_eq!(TEST_CAMPAIGNS[9], ("https://lin.ee/96fUUYg", "01M9N10J86W692HJWPR0Q4RX5C"));
}

#[tokio::test(start_paused = true)]
async fn first_start_adds_ten_custom_campaigns_offline_and_never_draws_by_itself() {
    let h = seeded();
    h.start();
    let cs = customs(&h);
    assert_eq!(cs.len(), 10);
    for (i, c) in cs.iter().enumerate() {
        let (url, key) = TEST_CAMPAIGNS[i];
        assert_eq!(c.key, key);
        assert_eq!(c.title, format!("測試抽選 {:02}", i + 1));
        assert_eq!(c.store.as_deref(), Some(STORE));
        assert_eq!(c.note.as_deref(), Some(url), "備註顯示原始短網址");
        assert_eq!((c.start_ms, c.end_ms), (None, None), "沒有起訖時間");
        assert_eq!(c.my_status, None);
    }
    // IPC 形狀：note 是 camelCase 欄位
    let v = serde_json::to_value(&cs[0]).unwrap();
    assert_eq!(v["note"], "https://lin.ee/xENPcUT");
    assert_eq!(v["store"], "測試活動");
    assert_eq!(v["source"], "custom");
    // 不連網（內建編號）、不建立任務、不會自動抽
    tokio::time::sleep(secs(600)).await;
    assert!(h.fake.requests().is_empty(), "啟動不得連任何網路：{:?}", h.fake.requests().len());
    assert!(h.core.jobs_snapshot().is_empty());
    // 旗標已記下
    let flags = std::fs::read_to_string(h.dir.path().join("data/flags.json")).unwrap();
    assert!(flags.contains("\"test_campaigns_seeded\": 1"), "{flags}");
}

#[tokio::test(start_paused = true)]
async fn restarting_does_not_duplicate() {
    let mut h = seeded();
    h.start();
    for _ in 0..3 {
        h.restart();
        let cs = customs(&h);
        assert_eq!(cs.len(), 10);
        let keys: std::collections::HashSet<_> = cs.iter().map(|c| c.key.clone()).collect();
        assert_eq!(keys.len(), 10);
    }
}

#[tokio::test(start_paused = true)]
async fn user_removal_is_permanent_across_restarts() {
    let mut h = seeded();
    h.start();
    h.core.remove_custom_campaign(TEST_CAMPAIGNS[2].1).unwrap();
    assert_eq!(customs(&h).len(), 9);
    h.restart();
    let cs = customs(&h);
    assert_eq!(cs.len(), 9, "刪掉的不會自動加回來");
    assert!(cs.iter().all(|c| c.key != TEST_CAMPAIGNS[2].1));
    // 全部刪掉也一樣
    for c in cs {
        h.core.remove_custom_campaign(&c.key).unwrap();
    }
    h.restart();
    assert!(customs(&h).is_empty());
    assert_eq!(h.core.remove_custom_campaign("01M8Y3957QHWZRYSZVX8N22TY4").unwrap_err().code, "campaign_not_found");
    // 使用者之後自己貼上同一個編號：照一般自訂活動處理（不帶「測試活動」標記）
    let c = h.core.add_custom_campaign("01M8Y3957QHWZRYSZVX8N22TY4").await.unwrap();
    assert_eq!(c.store, None);
    assert!(c.title.starts_with("自訂活動"));
}

#[tokio::test(start_paused = true)]
async fn upgrade_from_1_0_0_adds_missing_ones_once_without_overwriting_titles() {
    let mut h = seeded();
    h.start();
    h.core.shutdown();
    // 模擬 1.0.0 的資料夾：沒有 flags.json、自訂活動檔是舊格式（沒有 store／note／label 欄位），
    // 裡面有一筆使用者自己貼上的活動，和一筆「同編號但使用者改過標題」的活動
    let data = h.dir.path().join("data");
    std::fs::remove_file(data.join("flags.json")).unwrap();
    std::fs::write(
        data.join("custom-campaigns.json"),
        format!(
            r#"[{{"key":"01MUSER0000000000000000001","title":"我自己貼的活動","created_ms":1}},
                {{"key":"{}","title":"我改過的名字","created_ms":2}}]"#,
            TEST_CAMPAIGNS[1].1
        ),
    )
    .unwrap();
    h.restart();
    let cs = customs(&h);
    assert_eq!(cs.len(), 11, "1 筆自己貼的 + 10 筆測試活動（同編號的不重複）：{:?}", cs.iter().map(|c| &c.title).collect::<Vec<_>>());
    assert_eq!(cs[0].title, "我自己貼的活動", "原有的活動保持在前面");
    let existing = cs.iter().find(|c| c.key == TEST_CAMPAIGNS[1].1).unwrap();
    assert_eq!(existing.title, "我改過的名字", "同編號已存在：不覆蓋標題");
    assert_eq!(cs.iter().filter(|c| c.key == TEST_CAMPAIGNS[1].1).count(), 1);
    assert_eq!(cs.iter().filter(|c| c.title.starts_with("測試抽選")).count(), 9);
    // 再重啟不會再加
    h.restart();
    assert_eq!(customs(&h).len(), 11);
}

#[tokio::test(start_paused = true)]
async fn pasting_the_same_key_link_or_short_url_does_not_duplicate_or_retitle() {
    let h = seeded();
    h.start();
    let (url, key) = TEST_CAMPAIGNS[1];
    let a = h.core.add_custom_campaign(key).await.unwrap();
    let b = h.core.add_custom_campaign(&demo::liff_url(key)).await.unwrap();
    h.fake.add_short_link("t2", &demo::liff_url(key));
    let c = h.core.add_custom_campaign("http://127.0.0.1:9/s/t2").await.unwrap();
    for x in [&a, &b, &c] {
        assert_eq!(x.key, key);
        assert_eq!(x.title, "測試抽選 02");
        assert_eq!(x.note.as_deref(), Some(url));
    }
    assert_eq!(customs(&h).len(), 10);
    // 貼上新的編號：加在最前面，其他不動
    let n = h.core.add_custom_campaign("01MUSER0000000000000000002").await.unwrap();
    assert_eq!(customs(&h).len(), 11);
    assert_eq!(customs(&h)[0].key, n.key);
}

#[tokio::test(start_paused = true)]
async fn sync_and_source_switch_never_remove_them() {
    let mut h = seeded();
    h.start();
    let cs = demo::seed(&h.fake, h.now());
    for source in ["funbox", "beybladehunter", "funbox"] {
        h.core.set_source(source).unwrap();
        assert_eq!(customs(&h).len(), 10, "切到 {source}");
        h.core.refresh_catalog_and_resolve().await.unwrap();
        let st = h.core.app_state();
        assert_eq!(customs(&h).len(), 10, "同步 {source} 之後");
        assert_eq!(st.campaigns.iter().filter(|c| c.source == source).count(), cs.len());
    }
    // 同步失敗也不影響
    h.fake.set_funbox_html("<html>壞掉</html>".into());
    assert!(h.core.refresh_catalog().await.is_err());
    assert_eq!(customs(&h).len(), 10);
    // 來源回傳的活動和測試活動同編號：不重複顯示，仍保留測試活動那一筆
    h.fake.set_funbox_html(demo::funbox_html(&[demo::DemoCampaign {
        key: TEST_CAMPAIGNS[0].1.to_string(),
        store: "Funbox 某店".into(),
        city: "台北市".into(),
        product: "BX-54".into(),
        start_ms: Some(h.now() + 600_000),
        end_ms: h.now() + 7_200_000,
    }]));
    h.core.refresh_catalog_and_resolve().await.unwrap();
    assert_eq!(h.core.app_state().campaigns.iter().filter(|c| c.key == TEST_CAMPAIGNS[0].1).count(), 1);
    // 重啟後仍在
    h.restart();
    assert_eq!(customs(&h).len(), 10);
}

#[tokio::test(start_paused = true)]
async fn test_campaigns_draw_like_normal_ones_single_and_batch_and_keep_their_identity() {
    let h = seeded();
    h.start();
    let acct = h.login("alice", None).await;
    // 假伺服器上有活動 02、03、04（含真實標題）
    for i in [1, 2, 3] {
        h.fake.add_campaign(TEST_CAMPAIGNS[i].1, &format!("真實標題{}", i + 1));
    }
    // 登入並不會自動抽
    tokio::time::sleep(secs(120)).await;
    assert_eq!(h.fake.count("POST", "/draw"), 0);
    assert!(h.core.jobs_snapshot().is_empty());
    // 單獨抽 02
    let j = h.core.arm_job(now_req(TEST_CAMPAIGNS[1].1, &[&acct])).await.unwrap().remove(0);
    let d = h.wait_done(&j.id, secs(30)).await;
    assert_eq!((d.state, d.result.as_deref()), (JobState::Done, Some("WON")));
    // 批次：03、04（各自一次 arm_job，與前端批次抽選相同）
    let mut ids = vec![];
    for i in [2, 3] {
        ids.push(h.core.arm_job(now_req(TEST_CAMPAIGNS[i].1, &[&acct])).await.unwrap().remove(0).id);
    }
    for id in ids {
        assert_eq!(h.wait_done(&id, secs(30)).await.result.as_deref(), Some("WON"));
    }
    assert_eq!(h.fake.count("POST", "/draw"), 3, "只有被選的 3 個有抽");
    let cs = customs(&h);
    // 查到真實標題後：「測試抽選 NN・真實標題」，辨識度不丟
    assert_eq!(cs[1].title, "測試抽選 02・真實標題2");
    assert_eq!(cs[2].title, "測試抽選 03・真實標題3");
    assert_eq!(cs[3].title, "測試抽選 04・真實標題4");
    assert_eq!(cs[1].my_status, Some(MyStatus::Won));
    assert_eq!(cs[0].title, "測試抽選 01", "沒抽過的不變");
    assert_eq!(cs[0].my_status, None);
    // 再抽一次 02（已有結果）：標題不會變成「測試抽選 02・真實標題2・真實標題2」
    let j = h.core.arm_job(now_req(TEST_CAMPAIGNS[1].1, &[&acct])).await.unwrap().remove(0);
    assert_eq!(h.wait_done(&j.id, secs(30)).await.result.as_deref(), Some("ALREADY:WON"));
    assert_eq!(customs(&h)[1].title, "測試抽選 02・真實標題2");
    // 重啟後標題與結果仍在，且不會重新加入
    let mut h = h;
    h.restart();
    let cs = customs(&h);
    assert_eq!(cs.len(), 10);
    assert_eq!(cs[1].title, "測試抽選 02・真實標題2");
    assert_eq!(cs[1].my_status, Some(MyStatus::Won));
    // 抽選任務的 log 帶著活動名稱
    assert!(h.sink.logs().iter().any(|l| l.campaign.as_deref() == Some("測試抽選 03")));
}

#[tokio::test(start_paused = true)]
async fn removing_a_campaign_does_not_cancel_its_running_job() {
    let h = seeded();
    h.start();
    let acct = h.login("alice", None).await;
    let key = TEST_CAMPAIGNS[4].1;
    h.fake.add_campaign(key, "即將被移除");
    h.fake.script_draw(key, vec![linedraw_core::testing::Step::status(503), linedraw_core::testing::Step::won()]);
    let j = h.core.arm_job(now_req(key, &[&acct])).await.unwrap().remove(0);
    h.core.remove_custom_campaign(key).unwrap();
    assert_eq!(customs(&h).len(), 9);
    assert_eq!(h.wait_done(&j.id, secs(30)).await.result.as_deref(), Some("WON"), "已建立的任務照常完成");
}
