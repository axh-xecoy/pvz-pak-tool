// 二分定位: 为什么 scale.rs 每个文件 5ms 而 bench.rs 只要 0.5ms?
// 单线程, 2000 个文件 x 20KB, 每个变体用全新目录
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;
use pvz_pak_tool::utils::crypt_data;

fn timed(name: &str, dir: &Path, n: usize, mk: impl Fn(usize) -> Vec<u8>, use_bufwriter: bool, nested: bool) {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    let t = Instant::now();
    for i in 0..n {
        let path = if nested { dir.join(format!("d{}", i % 8)).join(format!("f{}.bin", i)) } else { dir.join(format!("f{}.bin", i)) };
        if nested { let _ = fs::create_dir_all(path.parent().unwrap()); }
        let data = mk(i);
        if use_bufwriter {
            let f = fs::File::create(&path).unwrap();
            let mut w = BufWriter::with_capacity(1024 * 1024, f);
            w.write_all(&data).unwrap();
        } else {
            let mut f = fs::File::create(&path).unwrap();
            f.write_all(&data).unwrap();
        }
    }
    let el = t.elapsed();
    println!("{:<28} {:>8.3}s  {:>6.3} ms/file", name, el.as_secs_f64(), el.as_secs_f64() * 1000.0 / n as f64);
    let _ = fs::remove_dir_all(dir);
}

fn main() {
    let base = r"E:\pkt_bench\_repro";
    let n = 2000usize;
    let fsize = 20000usize;

    // 真实 pak 数据
    let mut real = fs::read(r"E:\Code\Projects\pvz-pak-tool\main.pak").unwrap();
    crypt_data(&mut real);

    let ab = vec![0xABu8; fsize];
    let zeros = vec![0u8; fsize];
    let real_buf: Vec<u8> = real[1000000..1000000 + fsize].to_vec();

    timed("1. 0xAB, direct, flat", Path::new(&format!(r"{}\v1", base)), n, |_| ab.clone(), false, false);
    timed("2. zeros, direct, flat", Path::new(&format!(r"{}\v2", base)), n, |_| zeros.clone(), false, false);
    timed("3. real, direct, flat", Path::new(&format!(r"{}\v3", base)), n, |_| real_buf.clone(), false, false);
    timed("4. 0xAB, BufWriter, flat", Path::new(&format!(r"{}\v4", base)), n, |_| ab.clone(), true, false);
    timed("5. 0xAB, direct, nested", Path::new(&format!(r"{}\v5", base)), n, |_| ab.clone(), false, true);
    timed("6. 0xAB, direct, flat (again)", Path::new(&format!(r"{}\v6", base)), n, |_| ab.clone(), false, false);

    // 对照: PowerShell 风格 WriteAllBytes 语义 (一次性写入并关闭)
    let _ = fs::remove_dir_all(Path::new(base));
}