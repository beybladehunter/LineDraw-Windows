//! 預設的 10 個測試抽選活動（使用者提供，只供驗收與測試）。
//!
//! 活動編號直接內建（不靠啟動時連網解析短網址；離線也看得到）。以「自訂活動」的形式出現在活動清單：
//! 標題「測試抽選 01」…「測試抽選 10」、店家欄「測試活動」、備註顯示原始短網址、沒有起訖時間。
//! **不會自動抽**：和一般活動完全一樣，要使用者勾選或按「抽選」才會建立任務。
//!
//! 第一次啟動、以及從沒有這項功能的舊版升級（資料夾已存在）時各加入一次，之後用資料夾裡的旗標
//! （`flags.json` 的 `test_campaigns_seeded`）記住；使用者刪掉它們就不再自動加回來。
//! 已存在的同編號活動不重複、不覆蓋標題。

/// 備註欄用的店家名稱
pub const STORE: &str = "測試活動";

/// （原始短網址, 活動編號）。編號已用真實轉址查詢確認；`tests/protocol_keys_catalog.rs` 有對 `lin.ee` 的真實驗證。
pub const TEST_CAMPAIGNS: [(&str, &str); 10] = [
    ("https://lin.ee/xENPcUT", "01M8Y37N52YTJH5DVFW82WYTFD"),
    ("https://lin.ee/SqIrVmW", "01M8Y3957QHWZRYSZVX8N22TY4"),
    ("https://lin.ee/p6ZCIu7", "01M8Y39SHA9W01CXAV1GNP7F07"),
    ("https://lin.ee/Pb7KZZi", "01M8Y3A5Q9MFDQW13PS1RFSJGH"),
    ("https://lin.ee/V7HPOZG", "01M8Y3AJRQMM5K6S0DET2APCDF"),
    ("https://lin.ee/qcqE87f", "01M9N0W235JRJ8EMZ4RHPWJCK3"),
    ("https://lin.ee/wPRx2xg", "01M9N0XJNXWW96WTXWHVNPF9X0"),
    ("https://lin.ee/y3H6hk0", "01M9N0YEW3H4CVRHHHWFC70Q1B"),
    ("https://lin.ee/8xJUt0r", "01M9N0Z09M96JQJESQN5K5QXDF"),
    ("https://lin.ee/96fUUYg", "01M9N10J86W692HJWPR0Q4RX5C"),
];

/// 第 `n` 個（從 1 開始）的標題：「測試抽選 01」
pub fn label(n: usize) -> String {
    format!("測試抽選 {n:02}")
}

/// 資料夾旗標（`flags.json`）
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Flags {
    /// 1＝已經加入過測試活動（之後不再自動加回）
    #[serde(default)]
    pub test_campaigns_seeded: u32,
}
