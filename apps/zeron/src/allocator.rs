use std::alloc::{GlobalAlloc, Layout};
use std::sync::atomic::{AtomicBool, Ordering};

pub const HEAP_VM_TAG: std::ffi::c_long = 254;

const MI_OPTION_PURGE_DELAY: libmimalloc_sys::mi_option_t = 15;

static TAGGED: AtomicBool = AtomicBool::new(false);

pub struct Allocator;

#[inline]
fn tag_heap() {
    if !TAGGED.load(Ordering::Relaxed) {
        unsafe { libmimalloc_sys::mi_option_set(libmimalloc_sys::mi_option_os_tag, HEAP_VM_TAG) };
        unsafe { libmimalloc_sys::mi_option_set(MI_OPTION_PURGE_DELAY, 0) };
        TAGGED.store(true, Ordering::Relaxed);
    }
}

pub fn trim() {
    unsafe { libmimalloc_sys::mi_collect(true) };
}

unsafe impl GlobalAlloc for Allocator {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        tag_heap();
        unsafe { mimalloc::MiMalloc.alloc(layout) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        tag_heap();
        unsafe { mimalloc::MiMalloc.alloc_zeroed(layout) }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { mimalloc::MiMalloc.dealloc(ptr, layout) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        unsafe { mimalloc::MiMalloc.realloc(ptr, layout, new_size) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freed_memory_is_handed_back_at_once() {
        let held = vec![0u8; 1 << 20];
        drop(held);
        assert_eq!(unsafe { libmimalloc_sys::mi_option_get(MI_OPTION_PURGE_DELAY) }, 0);
    }

    #[repr(C)]
    #[derive(Default)]
    struct RegionInfo {
        protection: i32,
        user_tag: u32,
        pages_resident: u32,
        pages_shared_now_private: u32,
        pages_swapped_out: u32,
        pages_dirtied: u32,
        ref_count: u32,
        shadow_depth: u16,
        external_pager: u8,
        share_mode: u8,
        pages_reusable: u32,
    }

    const VM_REGION_EXTENDED_INFO: i32 = 13;

    unsafe extern "C" {
        static mach_task_self_: libc::mach_port_t;
        fn mach_vm_region(
            task: libc::mach_port_t,
            address: *mut u64,
            size: *mut u64,
            flavor: i32,
            info: *mut RegionInfo,
            count: *mut u32,
            object_name: *mut libc::mach_port_t,
        ) -> i32;
    }

    fn vm_tag(ptr: *const u8) -> u32 {
        let mut address = ptr as u64;
        let mut size = 0u64;
        let mut info = RegionInfo::default();
        let mut count = (std::mem::size_of::<RegionInfo>() / 4) as u32;
        let mut object = 0;
        let kr = unsafe {
            mach_vm_region(
                mach_task_self_,
                &mut address,
                &mut size,
                VM_REGION_EXTENDED_INFO,
                &mut info,
                &mut count,
                &mut object,
            )
        };
        assert_eq!(kr, 0, "mach_vm_region failed");
        assert!(
            address <= ptr as u64 && (ptr as u64) < address + size,
            "the region found holds the allocation"
        );
        info.user_tag
    }

    #[test]
    fn the_heap_is_tagged_as_heap_not_gpu_memory() {
        let small = Box::new([1u8; 64]);
        let large = vec![1u8; 64 << 20];
        for (what, ptr) in [("small", small.as_ptr()), ("large", large.as_ptr())] {
            assert_eq!(
                vm_tag(ptr),
                HEAP_VM_TAG as u32,
                "{what} allocation's region tag"
            );
        }
    }
}
