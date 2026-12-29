//! Icons from Lucide that gpui-kit-assets has, but doesn't put into the
//! program unless all 1,800 of them are wanted. Their licence is the one
//! that comes with it.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};
use gpui_component::Icon;
use gpui_kit_assets::Assets;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Extra {
    Archive,
    Camera,
    ChevronsUpDown,
    Clean,
    Clock,
    Cloud,
    Code,
    Database,
    Disc,
    Download,
    FileDown,
    Film,
    FolderTree,
    Gamepad,
    Gauge,
    GitBranch,
    Image,
    Layers,
    LayoutGrid,
    List,
    Lock,
    Music,
    Package,
    ScanSearch,
    Shield,
    Sliders,
    Trash,
    TrendingUp,
    Undo,
    Usb,
    Users,
    Zap,
}

/// Each one's path and picture.
macro_rules! files {
    ($($icon:ident $name:literal),* $(,)?) => {
        impl Extra {
            const ALL: &[(Extra, &str, &[u8])] = &[$((
                Extra::$icon,
                concat!("icons/", $name, ".svg"),
                include_bytes!(concat!("../../assets/icons/", $name, ".svg")),
            )),*];

            fn path(self) -> &'static str {
                match self {
                    $(Extra::$icon => concat!("icons/", $name, ".svg")),*
                }
            }
        }
    };
}

files! {
    Archive "archive",
    Camera "camera",
    ChevronsUpDown "chevrons-up-down",
    Clean "brush-cleaning",
    Clock "clock",
    Cloud "cloud",
    Code "code",
    Database "database",
    Disc "disc",
    Download "download",
    FileDown "file-down",
    Film "film",
    FolderTree "folder-tree",
    Gamepad "gamepad-2",
    Gauge "gauge",
    GitBranch "git-branch",
    Image "image",
    Layers "layers",
    LayoutGrid "layout-grid",
    List "list",
    Lock "lock",
    Music "music",
    Package "package",
    ScanSearch "scan-search",
    Shield "shield",
    Sliders "sliders-horizontal",
    Trash "trash",
    TrendingUp "trending-up",
    Undo "undo-2",
    Usb "usb",
    Users "users",
    Zap "zap",
}

impl From<Extra> for Icon {
    fn from(icon: Extra) -> Icon {
        Icon::empty().path(icon.path())
    }
}

/// The icon of the app itself.
pub const APP_ICON: &str = "icon.svg";

/// These, and those of gpui-component.
pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == APP_ICON {
            let icon = include_bytes!("../../assets/icon.svg");
            return Ok(Some(Cow::Borrowed(icon)));
        }
        match Extra::ALL.iter().find(|icon| icon.1 == path) {
            Some(icon) => Ok(Some(Cow::Borrowed(icon.2))),
            None => Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Assets.list(path)
    }
}

#[cfg(test)]
mod tests {
    use gpui_component::IconName;
    use gpui_component::IconNamed;

    use super::*;

    #[test]
    fn every_icon_is_there() {
        for (icon, path, _) in Extra::ALL {
            assert_eq!(icon.path(), *path);
            let file = Icons.load(path).unwrap().expect("no file");
            assert!(file.starts_with(b"<svg"), "{path}");
        }
        assert!(Icons.load(APP_ICON).unwrap().is_some());
        for icon in [
            IconName::HardDrive,
            IconName::Network,
            IconName::Settings,
            IconName::ChartPie,
            IconName::Globe,
            IconName::SquareTerminal,
            IconName::PanelRightOpen,
            IconName::PanelRightClose,
            IconName::ExternalLink,
            IconName::Copy,
            IconName::Bot,
            IconName::Cpu,
            IconName::File,
            IconName::FileText,
            IconName::Folder,
            IconName::FolderOpen,
            IconName::Calendar,
            IconName::SortAscending,
            IconName::SortDescending,
            IconName::User,
        ] {
            assert!(Icons.load(&icon.path()).unwrap().is_some());
        }
    }
}
