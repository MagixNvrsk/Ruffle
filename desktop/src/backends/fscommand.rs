use crate::custom_event::RuffleEvent;

use ruffle_core::external::FsCommandProvider;
use winit::event_loop::EventLoopProxy;

pub struct DesktopFSCommandProvider {
    pub event_loop: EventLoopProxy<RuffleEvent>,
}

impl FsCommandProvider for DesktopFSCommandProvider {
    fn on_fs_command(&self, command: &str, args: &str) -> bool {
        match command {
            "quit" => {
                // Игра завершилась сама (fscommand("quit")) — возвращаемся в каталог,
                // а не закрываем плеер.
                let _ = self.event_loop.send_event(RuffleEvent::CloseFile);
            }
            "fullscreen" => {
                match args {
                    "true" => {
                        let _ = self.event_loop.send_event(RuffleEvent::EnterFullScreen);
                    }
                    "false" => {
                        let _ = self.event_loop.send_event(RuffleEvent::ExitFullScreen);
                    }
                    _ => {}
                };
            }
            _ => return false,
        };

        true
    }
}
