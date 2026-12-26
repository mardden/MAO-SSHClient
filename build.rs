//! Puts the icon inside the Windows program: the taskbar (when pinned), shortcuts and Explorer read
//! it from there. Written as a compiled resource (.res), which the linkers of Microsoft and zig both
//! take, so no resource compiler is needed on Windows or on Linux.

use std::path::Path;

const ICON: &str = "packaging/windows/mao-sshclient.ico";
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = std::fs::read(ICON).expect("the icon is in the project");
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("icon.res");
    std::fs::write(&out, resources(&icon)).unwrap();
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

fn resources(ico: &[u8]) -> Vec<u8> {
    let long = |at: usize| u32::from_le_bytes(ico[at..at + 4].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    // An empty resource marks the file as a 32-bit .res.
    let mut res = Vec::new();
    add(&mut res, 0, 0, &[]);
    // The group is the .ico's own list, with the number of each picture instead of its place.
    let mut group = ico[..6].to_vec();
    for n in 1..=count {
        let entry = 6 + 16 * (n as usize - 1);
        let (size, at) = (long(entry + 8), long(entry + 12));
        add(&mut res, RT_ICON, n, &ico[at..at + size]);
        group.extend(&ico[entry..entry + 12]);
        group.extend(n.to_le_bytes());
    }
    add(&mut res, RT_GROUP_ICON, 1, &group);
    res
}

fn add(res: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    res.extend((data.len() as u32).to_le_bytes());
    res.extend(32u32.to_le_bytes()); // size of this header
    for number in [kind, id] {
        res.extend([0xff, 0xff]);
        res.extend(number.to_le_bytes());
    }
    res.extend([0; 4]); // data version
    let flags: u16 = if kind == 0 { 0 } else { 0x1010 }; // may be moved and discarded, as usual
    res.extend(flags.to_le_bytes());
    res.extend([0; 2]); // any language
    res.extend([0; 8]); // version and characteristics
    res.extend(data);
    res.resize(res.len().next_multiple_of(4), 0);
}
