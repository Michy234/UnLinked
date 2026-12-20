use std::ptr;
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    VirtualAlloc, VirtualProtect, MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// Write a 14-byte x86_64 absolute indirect jump: `FF 25 00 00 00 00 <addr64>`.
unsafe fn write_abs_jmp(dst: *mut u8, target: *const u8) {
    let mut stub = [0u8; 14];
    stub[0] = 0xFF;
    stub[1] = 0x25;
    // rip-relative disp32 = 0 (points immediately to the 8-byte target address)
    stub[6..14].copy_from_slice(&(target as usize as u64).to_le_bytes());
    ptr::copy_nonoverlapping(stub.as_ptr(), dst, 14);
}

/// Install an x86_64 inline detour at `target`, stealing `stolen_len` bytes (>= 14).
/// Caller MUST ensure the stolen instructions lie on exact instruction boundaries and contain
/// zero RIP-relative operands.
///
/// # Safety
/// Mutates executable code in-process.
pub unsafe fn install_detour(
    target: *mut u8,
    stolen_len: usize,
    detour: *const u8,
) -> Result<*const u8, String> {
    if target.is_null() || detour.is_null() {
        return Err("Detour target or replacement is null".to_string());
    }
    if stolen_len < 14 {
        return Err(format!("stolen_len ({stolen_len}) must be >= 14"));
    }

    let tramp_size = stolen_len + 14;
    let tramp = VirtualAlloc(
        ptr::null(),
        tramp_size,
        MEM_COMMIT | MEM_RESERVE,
        PAGE_EXECUTE_READWRITE,
    ) as *mut u8;
    if tramp.is_null() {
        return Err("VirtualAlloc failed for detour trampoline".to_string());
    }

    ptr::copy_nonoverlapping(target, tramp, stolen_len);
    write_abs_jmp(tramp.add(stolen_len), target.add(stolen_len));
    FlushInstructionCache(GetCurrentProcess(), tramp as *const _, tramp_size);

    let mut old_protect = 0u32;
    if VirtualProtect(target as *const _, stolen_len, PAGE_EXECUTE_READWRITE, &mut old_protect) == 0 {
        return Err("VirtualProtect(RWX) failed on detour target".to_string());
    }

    write_abs_jmp(target, detour);
    if stolen_len > 14 {
        ptr::write_bytes(target.add(14), 0x90, stolen_len - 14);
    }

    let mut tmp = 0u32;
    let _ = VirtualProtect(target as *const _, stolen_len, old_protect, &mut tmp);
    FlushInstructionCache(GetCurrentProcess(), target as *const _, stolen_len);

    Ok(tramp as *const u8)
}

/// Patch bytes inside executable memory and return the original bytes.
///
/// # Safety
/// Mutates executable code in-process.
pub unsafe fn patch_bytes_in_memory(target: *mut u8, new_bytes: &[u8]) -> Result<Vec<u8>, String> {
    if target.is_null() || new_bytes.is_empty() {
        return Err("Invalid patch target or empty payload".to_string());
    }
    let len = new_bytes.len();
    let mut old_protect = 0u32;
    if VirtualProtect(target as *const _, len, PAGE_EXECUTE_READWRITE, &mut old_protect) == 0 {
        return Err("VirtualProtect(RWX) failed for byte patch".to_string());
    }

    let mut orig = vec![0u8; len];
    ptr::copy_nonoverlapping(target, orig.as_mut_ptr(), len);
    ptr::copy_nonoverlapping(new_bytes.as_ptr(), target, len);

    let mut tmp = 0u32;
    let _ = VirtualProtect(target as *const _, len, old_protect, &mut tmp);
    FlushInstructionCache(GetCurrentProcess(), target as *const _, len);

    Ok(orig)
}
