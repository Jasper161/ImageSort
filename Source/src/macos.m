#import <AppKit/AppKit.h>
#include <errno.h>
#include <mach/mach.h>
#include <math.h>
#include <string.h>
#include <sys/attr.h>
#include <sys/mount.h>
#include <unistd.h>
#include <uuid/uuid.h>

// fgetattrlist queries the mount belonging to the open file, including after a rename.
int imagesort_volume_uuid(int fd, uint8_t uuid[16]) {
    struct attrlist request = {
        .bitmapcount = ATTR_BIT_MAP_COUNT,
        .volattr = ATTR_VOL_INFO | ATTR_VOL_UUID,
    };
    struct { uint32_t length; uuid_t uuid; } reply = {0};
    if (fgetattrlist(fd, &request, &reply, sizeof(reply), 0) < 0) return -1;
    if (reply.length != sizeof(reply) || uuid_is_null(reply.uuid)) {
        errno = ENOTSUP;
        return -1;
    }
    uuid_copy(uuid, reply.uuid);
    return 0;
}

bool imagesort_internal_volume(int fd) {
    @autoreleasepool {
        struct statfs mount;
        if (fstatfs(fd, &mount) < 0 || !(mount.f_flags & MNT_LOCAL)) return false;
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:mount.f_mntonname
                                                   isDirectory:YES relativeToURL:nil];
        NSDictionary *values = [url resourceValuesForKeys:@[NSURLVolumeIsInternalKey,
            NSURLVolumeIsRemovableKey, NSURLVolumeIsEjectableKey] error:nil];
        struct statfs current;
        return [values[NSURLVolumeIsInternalKey] isEqual:@YES]
            && [values[NSURLVolumeIsRemovableKey] isEqual:@NO]
            && [values[NSURLVolumeIsEjectableKey] isEqual:@NO]
            && statfs(mount.f_mntonname, &current) == 0
            && memcmp(&current.f_fsid, &mount.f_fsid, sizeof(mount.f_fsid)) == 0;
    }
}

uint64_t imagesort_total_memory(void) {
    @autoreleasepool { return NSProcessInfo.processInfo.physicalMemory; }
}

uint64_t imagesort_available_memory(void) {
    mach_port_t host = mach_host_self();
    vm_statistics64_data_t stats;
    mach_msg_type_number_t count = HOST_VM_INFO64_COUNT;
    kern_return_t result = host_statistics64(host, HOST_VM_INFO64, (host_info64_t)&stats, &count);
    mach_port_deallocate(mach_task_self(), host);
    if (result != KERN_SUCCESS) return 0;
    return ((uint64_t)stats.free_count + stats.inactive_count) * getpagesize();
}

bool imagesort_cursor(void *raw_view, int32_t *x, int32_t *y) {
    NSView *view = (__bridge NSView *)raw_view;
    NSWindow *window = view.window;
    if (!window) return false;
    NSPoint pos = [view convertPoint:window.mouseLocationOutsideOfEventStream fromView:nil];
    NSRect bounds = view.bounds;
    CGFloat scale = window.backingScaleFactor;
    *x = (int32_t)floor((pos.x - NSMinX(bounds)) * scale);
    *y = (int32_t)floor((view.isFlipped ? pos.y - NSMinY(bounds) : NSMaxY(bounds) - pos.y) * scale);
    return true;
}
