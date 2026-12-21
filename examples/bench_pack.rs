// 打包阶段耗时拆解
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;
use pvz_pak_tool::utils::{crypt_data, write_string_by_u8_head};
use pvz_pak_tool::pak::{FileInfo, PakInfo};

fn collect_files(dir: &Path, base_dir: &Path, out: &mut Vec<(String, PathBuf)>, stats: &mut u64) {
    let entries: Vec<_> = fs::read_dir(dir).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    for entry in entries {
        let path = entry.path();
        *stats += 1;
        let relative_path = path.strip_prefix(base_dir).unwrap();
        let relative_str = relative_path.to_string_lossy().replace('/', "\\");
        if path.is_file() {
            *stats += 1; // is_file 的 stat 开销计入
            out.push((relative_str, path));
        } else if path.is_dir() {
            collect_files(&path, base_dir, out, stats);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let src = args.get(1).cloned().unwrap_or_else(|| r"E:\pkt_bench_src".to_string());
    let out_pak = args.get(2).cloned().unwrap_or_else(|| r"E:\pkt_bench\packed.pak".to_string());

    // 阶段1: 收集文件 (复刻 pack.rs collect_files)
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut stat_count = 0u64;
    let t0 = Instant::now();
    collect_files(Path::new(&src), Path::new(&src), &mut files, &mut stat_count);
    let d_collect = t0.elapsed();
    println!("1. collect_files: {:?} ({} entries, {} files)", d_collect, stat_count, files.len());

    // 阶段2: metadata 循环
    let t1 = Instant::now();
    let mut file_infos = Vec::with_capacity(files.len());
    for (rel, p) in &files {
        let m = fs::metadata(p).unwrap();
        file_infos.push(FileInfo { file_name: rel.clone(), z_size: m.len() as u32, _size: m.len() as u32, _file_time: PakInfo::DEFAULT_FILE_TIME });
    }
    let d_meta = t1.elapsed();
    println!("2. metadata loop: {:?}", d_meta);

    // 阶段3: 写头部+数据 (当前实现: BufWriter 默认8KB + fs::read 每文件)
    let _ = fs::remove_file(&out_pak);
    let t2 = Instant::now();
    {
        let output_file = fs::File::create(&out_pak).unwrap();
        let mut writer = BufWriter::new(output_file); // 默认 8KB!
        writer.write_all(&PakInfo::MAGIC.to_le_bytes()).unwrap();
        writer.write_all(&PakInfo::VERSION.to_le_bytes()).unwrap();
        for fi in &file_infos {
            writer.write_all(&[0u8]).unwrap();
            write_string_by_u8_head(&mut writer, &fi.file_name).unwrap();
            writer.write_all(&fi.z_size.to_le_bytes()).unwrap();
            writer.write_all(&fi._file_time.to_le_bytes()).unwrap();
        }
        writer.write_all(&[PakInfo::INFO_END]).unwrap();
        for (_, p) in &files {
            let data = fs::read(p).unwrap();
            writer.write_all(&data).unwrap();
        }
        writer.flush().unwrap();
    }
    let d_write = t2.elapsed();
    println!("3. write header+data (8KB BufWriter, fs::read per file): {:?}", d_write);

    // 阶段4: 当前实现的加密二次遍历 (读回全文件 + XOR + 重写)
    let t3 = Instant::now();
    {
        let mut pak_data = fs::read(&out_pak).unwrap();
        crypt_data(&mut pak_data);
        fs::write(&out_pak, pak_data).unwrap();
    }
    let d_crypt = t3.elapsed();
    println!("4. encrypt pass (reread+XOR+rewrite): {:?}", d_crypt);

    println!("TOTAL: {:?}  => write phase is {:.0}%, encrypt pass {:.0}%",
        d_collect + d_meta + d_write + d_crypt,
        100.0 * d_write.as_secs_f64() / (d_collect.as_secs_f64()+d_meta.as_secs_f64()+d_write.as_secs_f64()+d_crypt.as_secs_f64()),
        100.0 * d_crypt.as_secs_f64() / (d_collect.as_secs_f64()+d_meta.as_secs_f64()+d_write.as_secs_f64()+d_crypt.as_secs_f64()));

    let _ = fs::remove_file(&out_pak);
}