//! 候选判定缓存（D4-07）。
//!
//! 缓存键包含原件、有序行序列、写入器、两版构建、种子、目标和规则。
//! 只复用当次确定的命中或未命中。未知不缓存。独立复验绕过缓存。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::candidate_verdict::CandidateVerdictKind;

/// 一次约简任务内不变的缓存作用域。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CacheScope {
    pub original_digest: String,
    pub writer: String,
    pub left_build: String,
    pub right_build: String,
    pub seed_digest: String,
    pub target_digest: String,
    pub profile_digest: String,
}

/// 作用域加上有序行序列。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CacheKey {
    pub scope: CacheScope,
    pub rows: Vec<u64>,
}

/// 逻辑判定、缓存命中和真实进程启动次数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheStats {
    pub logical_judgments: u64,
    pub cache_hits: u64,
    pub process_launches: u64,
}

/// 当次约简的候选缓存。
#[derive(Debug, Clone)]
pub struct CandidateCache {
    entries: BTreeMap<CacheKey, CandidateVerdictKind>,
    stats: CacheStats,
    enabled: bool,
}

impl Default for CandidateCache {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            stats: CacheStats::default(),
            enabled: true,
        }
    }
}

impl CandidateCache {
    /// 关闭缓存后每次判定都实际执行，且不写入条目。
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn stats(&self) -> CacheStats {
        self.stats
    }

    /// 查询或执行一次候选判定。`bypass` 为真时强制实际执行，供独立复验使用。
    pub fn judge<F>(
        &mut self,
        scope: &CacheScope,
        rows: &[u64],
        bypass: bool,
        run: F,
    ) -> CandidateVerdictKind
    where
        F: FnOnce() -> (CandidateVerdictKind, u64),
    {
        self.stats.logical_judgments += 1;
        let key = CacheKey {
            scope: scope.clone(),
            rows: rows.to_vec(),
        };
        if self.enabled && !bypass {
            if let Some(cached) = self.entries.get(&key).copied() {
                self.stats.cache_hits += 1;
                return cached;
            }
        }
        let (verdict, launches) = run();
        self.stats.process_launches += launches;
        if self.enabled
            && matches!(
                verdict,
                CandidateVerdictKind::Hit | CandidateVerdictKind::Miss
            )
        {
            self.entries.insert(key, verdict);
        }
        verdict
    }
}
