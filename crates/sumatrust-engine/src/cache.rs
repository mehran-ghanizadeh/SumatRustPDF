use crate::DocHandle;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use sumatrust_core::model::{RenderMode, RenderedPage, Rotation};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub handle: DocHandle,
    pub page: usize,
    /// Quantized scale (scale * 1000.0 rounded) for stable hashing.
    pub scale_milli: u32,
    pub rotation: Rotation,
    pub mode: RenderMode,
}

impl CacheKey {
    pub fn new(handle: DocHandle, page: usize, scale: f64, rotation: Rotation, mode: RenderMode) -> Self {
        Self {
            handle,
            page,
            scale_milli: (scale.max(0.01) * 1000.0).round() as u32,
            rotation,
            mode,
        }
    }
}

/// Byte-budgeted LRU cache for rendered pages.
pub struct PageCache {
    max_bytes: usize,
    current_bytes: usize,
    entries: HashMap<CacheKey, (Arc<RenderedPage>, usize)>,
    order: VecDeque<CacheKey>,
}

impl PageCache {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes: max_bytes.max(1024 * 1024),
            current_bytes: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn get(&mut self, key: &CacheKey) -> Option<Arc<RenderedPage>> {
        let page = self.entries.get(key).map(|(p, _)| Arc::clone(p))?;
        self.touch(*key);
        Some(page)
    }

    pub fn insert(&mut self, key: CacheKey, page: Arc<RenderedPage>) {
        let bytes = page.bgra.len();
        if let Some((_, old_bytes)) = self.entries.remove(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(old_bytes);
            self.order.retain(|k| k != &key);
        }
        while self.current_bytes + bytes > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, b)) = self.entries.remove(&oldest) {
                self.current_bytes = self.current_bytes.saturating_sub(b);
            }
        }
        self.current_bytes += bytes;
        self.entries.insert(key, (page, bytes));
        self.order.push_back(key);
    }

    pub fn remove_doc(&mut self, handle: DocHandle) {
        self.order.retain(|k| k.handle != handle);
        self.entries.retain(|k, (_, b)| {
            if k.handle == handle {
                self.current_bytes = self.current_bytes.saturating_sub(*b);
                false
            } else {
                true
            }
        });
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn touch(&mut self, key: CacheKey) {
        self.order.retain(|k| k != &key);
        self.order.push_back(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_page(bytes: usize) -> Arc<RenderedPage> {
        Arc::new(RenderedPage {
            width: 10,
            height: 10,
            stride: 40,
            bgra: vec![0u8; bytes],
            image_boxes: Vec::new(),
        })
    }

    #[test]
    fn evicts_oldest_when_over_budget() {
        let mut cache = PageCache::new(1024 * 1024); // 1 MiB
        let h = DocHandle(1);
        let k1 = CacheKey::new(h, 0, 1.0, Rotation::Deg0, RenderMode::Original);
        let k2 = CacheKey::new(h, 1, 1.0, Rotation::Deg0, RenderMode::Original);
        let k3 = CacheKey::new(h, 2, 1.0, Rotation::Deg0, RenderMode::Original);

        cache.insert(k1, dummy_page(450_000));
        cache.insert(k2, dummy_page(450_000));
        assert!(cache.get(&k1).is_some()); // k1 is now MRU; k2 is LRU
        cache.insert(k3, dummy_page(450_000)); // should evict k2
        assert!(cache.get(&k2).is_none());
        assert!(cache.get(&k1).is_some());
        assert!(cache.get(&k3).is_some());
    }
}
