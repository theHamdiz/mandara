//! What one plugin's WebAssembly may use. wasmtime's own `StoreLimits`
//! caps each linear memory and each table by itself, and a component may
//! hold many (one per core instance, or several in one module), so this
//! counts them together.

use super::MAX_PLUGIN_MEMORY;

/// Instances, tables, memories and table entries one plugin may create (a
/// component is a handful of core instances; generous, but bounded). An
/// empty memory still reserves gigabytes of address space.
const MAX_INSTANCES: usize = 64;
const MAX_TABLES: usize = 64;
const MAX_MEMORIES: usize = 64;
/// Entries of all the plugin's tables.
const MAX_TABLE_ELEMENTS: usize = 100_000;

/// Growth past a limit traps (which disables the plugin) instead of taking
/// the shell's memory.
pub struct PluginLimits {
    store: wasmtime::StoreLimits,
    /// Bytes of all the plugin's linear memories. WebAssembly memory never
    /// shrinks, and a growth that fails ends the plugin, so it only rises.
    memory: usize,
    /// Entries of all the plugin's tables, which never shrink either.
    table_elements: usize,
}

impl PluginLimits {
    pub fn new() -> Self {
        let store = wasmtime::StoreLimitsBuilder::new().memory_size(MAX_PLUGIN_MEMORY).instances(MAX_INSTANCES).tables(MAX_TABLES).memories(MAX_MEMORIES).table_elements(MAX_TABLE_ELEMENTS).trap_on_grow_failure(true).build();
        Self { store, memory: 0, table_elements: 0 }
    }
}

impl wasmtime::ResourceLimiter for PluginLimits {
    fn memory_growing(&mut self, current: usize, desired: usize, maximum: Option<usize>) -> wasmtime::Result<bool> {
        let total = self.memory.saturating_add(desired.saturating_sub(current));
        if total > MAX_PLUGIN_MEMORY {
            wasmtime::bail!("its memories would take {total} bytes together (at most {MAX_PLUGIN_MEMORY})");
        }
        let allowed = self.store.memory_growing(current, desired, maximum)?;
        if allowed {
            self.memory = total;
        }
        Ok(allowed)
    }

    fn memory_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        self.store.memory_grow_failed(error)
    }

    fn table_growing(&mut self, current: usize, desired: usize, maximum: Option<usize>) -> wasmtime::Result<bool> {
        let total = self.table_elements.saturating_add(desired.saturating_sub(current));
        if total > MAX_TABLE_ELEMENTS {
            wasmtime::bail!("its tables would hold {total} entries together (at most {MAX_TABLE_ELEMENTS})");
        }
        let allowed = self.store.table_growing(current, desired, maximum)?;
        if allowed {
            self.table_elements = total;
        }
        Ok(allowed)
    }

    fn table_grow_failed(&mut self, error: wasmtime::Error) -> wasmtime::Result<()> {
        self.store.table_grow_failed(error)
    }

    fn instances(&self) -> usize {
        self.store.instances()
    }

    fn tables(&self) -> usize {
        self.store.tables()
    }

    fn memories(&self) -> usize {
        self.store.memories()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmtime::{Engine, Instance, Module, Store};

    const TABLE_SECTION: u8 = 4;
    const MEMORY_SECTION: u8 = 5;
    /// No maximum, at least 640 pages (LEB128).
    const FORTY_MIB: &[u8] = &[0x00, 0x80, 0x05];
    const EMPTY: &[u8] = &[0x00, 0x00];
    /// Function references, no maximum, at least 60,000 (LEB128).
    const MANY_ENTRIES: &[u8] = &[0x70, 0x00, 0xe0, 0xd4, 0x03];

    /// Starts a module whose only section holds `count` times `item`.
    fn start(section: u8, item: &[u8], count: u8) -> wasmtime::Result<PluginLimits> {
        let items = item.repeat(usize::from(count));
        let mut wasm = b"\0asm\x01\0\0\0".to_vec();
        // The length in two LEB128 bytes.
        let length = items.len() + 1;
        wasm.extend([section, (length & 0x7f) as u8 | 0x80, (length >> 7) as u8, count]);
        wasm.extend(items);
        // No address space reserved up front: 64 memories at the default
        // 4 GiB each would not fit some machines' address space, or a
        // `ulimit -v`. What is counted doesn't depend on it.
        let mut config = wasmtime::Config::new();
        config.memory_reservation(0).memory_guard_size(0);
        let engine = Engine::new(&config)?;
        let mut store = Store::new(&engine, PluginLimits::new());
        store.limiter(|limits| limits);
        Instance::new(&mut store, &Module::new(&engine, wasm)?, &[])?;
        Ok(store.into_data())
    }

    #[test]
    fn a_plugins_memories_share_one_limit() {
        assert_eq!(start(MEMORY_SECTION, FORTY_MIB, 1).unwrap().memory, 40 << 20);
        let refused = format!("{:#}", start(MEMORY_SECTION, FORTY_MIB, 2).err().unwrap());
        assert!(refused.contains("together"), "{refused}");
    }

    #[test]
    fn a_plugins_tables_share_one_limit() {
        assert_eq!(start(TABLE_SECTION, MANY_ENTRIES, 1).unwrap().table_elements, 60_000);
        let refused = format!("{:#}", start(TABLE_SECTION, MANY_ENTRIES, 2).err().unwrap());
        assert!(refused.contains("together"), "{refused}");
    }

    #[test]
    fn empty_memories_are_counted() {
        let most = u8::try_from(MAX_MEMORIES).unwrap();
        assert!(start(MEMORY_SECTION, EMPTY, most).is_ok());
        assert!(start(MEMORY_SECTION, EMPTY, most + 1).is_err());
    }

    #[test]
    fn growth_counts_once() {
        use wasmtime::ResourceLimiter as _;
        let mut limits = PluginLimits::new();
        assert!(limits.memory_growing(0, 10 << 20, None).unwrap());
        assert!(limits.memory_growing(10 << 20, 30 << 20, None).unwrap());
        assert!(limits.memory_growing(0, 34 << 20, None).unwrap());
        assert_eq!(limits.memory, MAX_PLUGIN_MEMORY);
        assert!(limits.memory_growing(30 << 20, (30 << 20) + 1, None).is_err());
    }
}
