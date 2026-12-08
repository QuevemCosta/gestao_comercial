//! Limitador de taxa em memória para tentativas de login (proteção contra força bruta).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DEFAULT_MAX_FAILURES: usize = 5;
const DEFAULT_WINDOW: Duration = Duration::from_secs(60);
const MAX_TRACKED_KEYS: usize = 4096;

/// Controla falhas consecutivas de autenticação em janela deslizante por chave (usuário normalizado).
#[derive(Clone)]
pub struct LoginRateLimiter {
    max_failures: usize,
    window: Duration,
    buckets: Arc<Mutex<HashMap<String, VecDeque<Instant>>>>,
}

impl Default for LoginRateLimiter {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_FAILURES, DEFAULT_WINDOW)
    }
}

impl LoginRateLimiter {
    pub fn new(max_failures: usize, window: Duration) -> Self {
        Self {
            max_failures: max_failures.max(1),
            window,
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Verifica se a chave está temporariamente bloqueada. Em caso positivo, devolve segundos restantes.
    pub fn check_blocked(&self, key: &str) -> Option<u64> {
        let now = Instant::now();
        let Ok(mut map) = self.buckets.lock() else {
            return None;
        };
        let queue = map.get_mut(key)?;
        prune_queue(queue, now, self.window);
        if queue.len() >= self.max_failures {
            let oldest = *queue.front()?;
            let remaining = self
                .window
                .saturating_sub(now.saturating_duration_since(oldest));
            Some(remaining.as_secs().max(1))
        } else {
            if queue.is_empty() {
                map.remove(key);
            }
            None
        }
    }

    /// Registra uma tentativa falha para `key`.
    pub fn record_failure(&self, key: &str) {
        let now = Instant::now();
        let Ok(mut map) = self.buckets.lock() else {
            return;
        };
        if map.len() >= MAX_TRACKED_KEYS && !map.contains_key(key) {
            map.retain(|_, q| {
                prune_queue(q, now, self.window);
                !q.is_empty()
            });
        }
        let queue = map.entry(key.to_owned()).or_default();
        prune_queue(queue, now, self.window);
        queue.push_back(now);
    }

    /// Limpa o histórico de falhas após autenticação bem-sucedida.
    pub fn record_success(&self, key: &str) {
        if let Ok(mut map) = self.buckets.lock() {
            map.remove(key);
        }
    }
}

fn prune_queue(queue: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while let Some(&ts) = queue.front() {
        if now.saturating_duration_since(ts) >= window {
            queue.pop_front();
        } else {
            break;
        }
    }
}
