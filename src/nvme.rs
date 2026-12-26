//! Health log of NVMe drives, asked straight to the drive (Windows 10+): `Get-StorageReliabilityCounter` leaves out the
//! critical warning, the spare blocks and the media errors. Only reads.

/// Critical warning bits, temperature (°C), spare (%), its limit (%), life used (%), units written (512,000 bytes each),
/// power cycles, hours on, unsafe shutdowns and media errors.
pub type Health = [u64; 10];

/// The 512 bytes of log page 2. `None` when they are all the same: some drivers accept the question and leave them blank.
fn health(log: &[u8]) -> Option<Health> {
    if log.len() != 512 || log.iter().all(|b| *b == log[0]) {
        return None;
    }
    // Counters have 128 bits.
    let count = |at: usize| u64::try_from(u128::from_le_bytes(log[at..at + 16].try_into().unwrap())).unwrap_or(u64::MAX);
    let kelvin = u16::from_le_bytes([log[1], log[2]]);
    Some([log[0].into(), kelvin.saturating_sub(273).into(), log[3].into(), log[4].into(), log[5].into(), count(48), count(112), count(128), count(144), count(160)])
}

/// The log inside what Windows answered: a descriptor (version and size), then the protocol data, which says where the log is.
fn log_in(answer: &[u8]) -> Option<&[u8]> {
    let word = |at: usize| Some(u32::from_le_bytes(answer.get(at..at + 4)?.try_into().ok()?) as usize);
    let (offset, len) = (word(24)?, word(28)?);
    if word(0)? != 48 || word(4)? != 48 || offset < 40 || len < 512 {
        return None;
    }
    let start = offset.checked_add(8)?;
    answer.get(start..start.checked_add(512)?)
}

/// The variable `saude.ps1` expects: disk number -> its numbers. No drive gets to 12 digits, and longer ones wouldn't fit in
/// the command line with many disks.
pub fn table(disks: &[(u32, Health)]) -> String {
    let rows: Vec<_> = disks.iter().map(|(n, h)| format!("{n}={}", h.map(|v| v.min(999_999_999_999).to_string()).join(","))).collect();
    format!("$Nvme = @{{{}}}", rows.join(";"))
}

/// Every NVMe drive that answers. At most 16, so that the script still fits in the command line.
#[cfg(windows)]
pub fn read_all() -> Vec<(u32, Health)> {
    (0..32).filter_map(|n| Some((n, read(n)?))).take(16).collect()
}

#[cfg(windows)]
fn read(disk: u32) -> Option<Health> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(h: *mut std::ffi::c_void, code: u32, input: *const u32, in_len: u32, output: *mut u32, out_len: u32, returned: *mut u32, overlapped: *mut std::ffi::c_void) -> i32;
    }
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    let drive = std::fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\PhysicalDrive{disk}")).ok()?;
    // Asked to the device, then to its adapter (what some drivers want, a few of them only for "all namespaces").
    [(50, 0), (49, 0), (49, u32::MAX)].into_iter().find_map(|(property, sub_value)| {
        let mut buf = [0u32; 140]; // 560 bytes: 8 of the question, 40 of protocol data, 512 of log
        // Property, standard query; NVMe, log page, page 2 (health), sub-value, where the log goes and its size.
        buf[..8].copy_from_slice(&[property, 0, 3, 2, 2, sub_value, 40, 512]);
        let (size, mut returned) = (size_of_val(&buf) as u32, 0);
        // SAFETY: the handle is open during the call, and both lengths are the size of the buffer, which outlives it.
        let ok = unsafe { DeviceIoControl(drive.as_raw_handle(), IOCTL_STORAGE_QUERY_PROPERTY, buf.as_ptr(), size, buf.as_mut_ptr(), size, &mut returned, std::ptr::null_mut()) };
        let bytes: Vec<u8> = buf.iter().flat_map(|w| w.to_le_bytes()).take(returned as usize).collect();
        if ok == 0 { None } else { health(log_in(&bytes)?) }
    })
}

#[test]
fn health_log_is_read_field_by_field() {
    let mut log = [0; 512];
    log[..6].copy_from_slice(&[0b100, 0x3B, 0x01, 97, 10, 104]); // 315 K; the life used may pass 100%
    log[48..52].copy_from_slice(&2_000_000u32.to_le_bytes());
    log[112] = 200;
    log[128..130].copy_from_slice(&5000u16.to_le_bytes());
    log[144] = 7;
    log[160 + 8] = 1; // 2^64 errors
    let read = Some([4, 42, 97, 10, 104, 2_000_000, 200, 5000, 7, u64::MAX]);
    assert_eq!(health(&log), read);
    // Left blank by the driver.
    assert_eq!((health(&[0; 512]), health(&[0xFF; 512]), health(&log[..511])), (None, None, None));

    let mut answer = vec![0; 48];
    for (at, v) in [(0, 48u32), (4, 48), (8, 3), (12, 2), (16, 2), (24, 40), (28, 512)] {
        answer[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    answer.extend(log);
    assert_eq!(log_in(&answer).and_then(health), read);
    // Cut short, or saying something that doesn't fit: nothing is read.
    assert_eq!((log_in(&answer[..559]), log_in(&answer[..20]), log_in(&[])), (None, None, None));
    for (at, v) in [(0, 0u32), (4, 40), (24, 0), (24, 41), (24, u32::MAX), (28, 0)] {
        let mut wrong = answer.clone();
        wrong[at..at + 4].copy_from_slice(&v.to_le_bytes());
        assert_eq!(log_in(&wrong), None, "{at} = {v}");
    }
    assert_eq!((table(&[]).as_str(), table(&[(0, [1; 10]), (3, [2; 10])]).as_str()), ("$Nvme = @{}", "$Nvme = @{0=1,1,1,1,1,1,1,1,1,1;3=2,2,2,2,2,2,2,2,2,2}"));
    assert_eq!(table(&[(1, [0, 0, 0, 0, 0, 0, 0, 0, 0, u64::MAX])]), "$Nvme = @{1=0,0,0,0,0,0,0,0,0,999999999999}");
}
