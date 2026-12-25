use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::i18n::{self, Key};
use anyhow::{Context, Result, bail};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launcher {
    pub name: String,
    pub path: PathBuf,
}

pub fn config_path() -> PathBuf {
    dirs::config_dir()
        .or_else(dirs::data_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Toolbox")
        .join("launchers.txt")
}

pub fn load() -> Vec<Launcher> {
    load_from(&config_path())
}

pub fn save(list: &[Launcher]) -> Result<()> {
    save_to(&config_path(), list)
}

/// 从配置文件读取快捷入口；文件不存在返回空列表，忽略空行和没有制表符的行。
pub fn load_from(path: &Path) -> Vec<Launcher> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(_) => return Vec::new(),
    };
    content
        .lines()
        .filter_map(|line| {
            let (name, path_str) = line.split_once('\t')?;
            if name.is_empty() {
                return None;
            }
            Some(Launcher {
                name: name.to_string(),
                path: PathBuf::from(path_str),
            })
        })
        .collect()
}

/// 名称中的制表符和换行会破坏“每行一条”的文件格式，保存时替换为空格。
fn sanitize_name(name: &str) -> String {
    name.chars()
        .map(|c| match c { '\t' | '\n' | '\r' => ' ', c => c })
        .collect()
}

pub fn save_to(path: &Path, list: &[Launcher]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| i18n::fmt(Key::ErrCreateDir, &[&parent.display()]))?;
    }
    let content = list
        .iter()
        .map(|launcher| format!("{}\t{}", sanitize_name(&launcher.name), launcher.path.display()))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(path, content)
        .with_context(|| format!("{}: {}", i18n::t(Key::ErrLauncherWrite), path.display()))?;
    Ok(())
}

pub fn add(list: &mut Vec<Launcher>, path: PathBuf) -> Result<()> {
    if !path.is_file() {
        bail!("{}: {}", i18n::t(Key::ErrProgramMissing), path.display());
    }
    // Windows 路径大小写不敏感，按忽略大小写比较去重
    for existing in list.iter() {
        if existing.path.as_os_str().eq_ignore_ascii_case(path.as_os_str()) {
            bail!("{}", i18n::t(Key::ErrLauncherDuplicate));
        }
    }
    let name = path
        .file_stem()
        .and_then(OsStr::to_str)
        .map(|stem| stem.to_string())
        .unwrap_or_else(|| path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string_lossy().to_string()));
    list.push(Launcher { name, path });
    Ok(())
}

pub fn launch(launcher: &Launcher) -> Result<()> {
    if !launcher.path.is_file() {
        bail!("{}: {}", i18n::t(Key::ErrProgramMissing), launcher.path.display());
    }
    let mut command = std::process::Command::new(&launcher.path);
    if let Some(parent) = launcher.path.parent() {
        if parent.exists() {
            command.current_dir(parent);
        }
    }
    let _child = command
        .spawn()
        .with_context(|| format!("{}: {}", i18n::t(Key::ErrLaunchStart), launcher.path.display()))?;
    Ok(())
}

/// 弹出文件选择框挑选程序；用户取消时返回 Ok(None)。
pub fn pick_program(owner: *mut std::ffi::c_void) -> Result<Option<PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    let mut file_buffer = vec![0u16; 2048];
    let filter: Vec<u16> = format!(
        "{}\0*.exe\0{}\0*.*\0\0",
        i18n::t(Key::FilterExe),
        i18n::t(Key::FilterAll)
    )
    .encode_utf16()
    .collect();
    let title: Vec<u16> = format!("{}\0", i18n::t(Key::PickerTitle)).encode_utf16().collect();

    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: file_buffer.as_mut_ptr(),
        nMaxFile: file_buffer.len() as u32,
        lpstrTitle: title.as_ptr(),
        Flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_HIDEREADONLY,
        ..Default::default()
    };

    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        return Ok(None);
    }

    let end = file_buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(file_buffer.len());
    Ok(Some(PathBuf::from(std::ffi::OsString::from_wide(&file_buffer[..end]))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("toolbox_launchers_test_{tag}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试临时目录");
        dir
    }

    #[test]
    fn save_to_and_load_from_roundtrip() {
        let dir = test_dir("roundtrip");
        let path = dir.join("launchers.txt");

        // 文件不存在时返回空列表
        assert_eq!(load_from(&path), Vec::new());

        let list = vec![
            Launcher {
                name: "记事本".to_string(),
                path: PathBuf::from("C:\\Windows\\System32\\notepad.exe"),
            },
            Launcher {
                name: "cmd".to_string(),
                path: PathBuf::from("C:\\Windows\\System32\\cmd.exe"),
            },
        ];
        save_to(&path, &list).expect("写入配置失败");
        assert_eq!(load_from(&path), list);

        // 忽略空行和没有制表符的行
        std::fs::write(&path, "\n  \n没有制表符的行\n名称\t路径\n").expect("写入测试内容失败");
        assert_eq!(
            load_from(&path),
            vec![Launcher {
                name: "名称".to_string(),
                path: PathBuf::from("路径"),
            }]
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn name_tab_and_newline_are_sanitized_on_save() {
        let dir = test_dir("sanitize");
        let path = dir.join("launchers.txt");
        let list = vec![Launcher {
            name: "换\t行\n名称".to_string(),
            path: PathBuf::from("C:\\a.exe"),
        }];
        save_to(&path, &list).expect("写入配置失败");

        let content = std::fs::read_to_string(&path).expect("读取配置失败");
        assert_eq!(content, "换 行 名称\tC:\\a.exe");
        assert_eq!(
            load_from(&path),
            vec![Launcher {
                name: "换 行 名称".to_string(),
                path: PathBuf::from("C:\\a.exe"),
            }]
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn add_extracts_name_and_rejects_duplicates() {
        let dir = test_dir("add");
        let file = dir.join("TestApp.exe");
        std::fs::write(&file, "").expect("创建测试文件失败");

        let mut list = Vec::new();
        add(&mut list, file.clone()).expect("添加失败");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "TestApp");
        assert_eq!(list[0].path, file);

        // 完全相同的路径应拒绝
        let error = add(&mut list, file.clone()).expect_err("重复添加应当报错");
        assert!(error.to_string().        contains(i18n::t(Key::ErrLauncherDuplicate)));

        // Windows 文件系统大小写不敏感：同一文件、不同大小写的路径也应去重
        if cfg!(windows) {
            let upper = dir.join("TESTAPP.EXE");
            let error = add(&mut list, upper).expect_err("大小写不同的重复路径应当报错");
            assert!(error.to_string().        contains(i18n::t(Key::ErrLauncherDuplicate)));
            assert_eq!(list.len(), 1);
        }

        // 不存在的程序应报错
        let missing = dir.join("missing.exe");
        let error = add(&mut list, missing).expect_err("不存在的程序应当报错");
        assert!(error.to_string().contains(i18n::t(Key::ErrProgramMissing)));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn launch_rejects_missing_path() {
        let launcher = Launcher {
            name: "missing".to_string(),
            path: std::env::temp_dir().join("toolbox_launchers_test_not_exist.exe"),
        };
        let error = launch(&launcher).expect_err("不存在的程序应当报错");
        assert!(error.to_string().contains(i18n::t(Key::ErrProgramMissing)));
    }
}
