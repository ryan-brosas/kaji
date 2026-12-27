// Trusted fixture adapter. Only the included block is guest source.
#![no_std]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    core::arch::wasm32::unreachable()
}

#[link(wasm_import_module = "kaji")]
unsafe extern "C" {
    safe fn grep(query: u32) -> u32;
    safe fn read(line: u32, limit: u32) -> u32;
}

struct Tools;
impl Tools {
    fn grep(&self, query: &str) -> Result<u32, ()> {
        // The fixture ABI uses one interned query. Zero signals failure.
        if query != "fn rejects_extra_arguments" {
            return Err(());
        }
        let line = grep(1);
        if line == 0 { Err(()) } else { Ok(line) }
    }
    fn read(&self, line: u32, limit: u32) -> Result<u32, ()> {
        let page = read(line, limit);
        if page == 0 { Err(()) } else { Ok(page) }
    }
}

#[forbid(unsafe_code)]
fn program(kaji: Tools) -> Result<u32, ()> {
    include!("guest.rs")
}

// SAFETY: the fixture defines one entry point and no other export named run.
#[unsafe(no_mangle)]
pub extern "C" fn run() -> u32 {
    program(Tools).unwrap_or(0)
}
