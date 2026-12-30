//! Resident child-session inspector for a Rex window. The daemon owns selection and layout.

#[cfg(not(unix))]
pub fn run(_args: &[String]) -> i32 {
    1
}

#[cfg(unix)]
pub use unix::run;

#[cfg(unix)]
mod unix {
    use super::super::protocol::{DockCheckIn, DockItem, DockSnapshot, DockStatus, Down, Up};
    use crate::ipc::{transport, write_msg, ClientMsg, MessageReader, ServerMsg};
    use std::borrow::Cow;
    use std::collections::HashMap;
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::fd::AsFd;
    use tokio::io::{unix::AsyncFd, BufReader, Interest};
    use tokio::signal::unix::{signal, SignalKind};
    #[cfg(any(not(target_os = "macos"), test))]
    use tokio::sync::Notify;
    use tokio::time::{sleep_until, Duration, Instant};

    pub fn run(args: &[String]) -> i32 {
        let (server, ids) = match args {
            [flag, server, rest @ ..] if flag == "--server" => (Some(server.clone()), rest),
            _ => (None, args),
        };
        let [session_id, window_id, master_block_id] = ids else {
            eprintln!("usage: AskHuman __rex-child-dock [--server <srv>] <session_id> <window_id> <master_block_id>");
            return 2;
        };
        let dock_block_id = std::env::var("REX_BLOCK").unwrap_or_default();
        if dock_block_id.trim().is_empty() {
            eprintln!("askhuman rex-child-dock: missing REX_BLOCK");
            return 1;
        }
        let check_in = DockCheckIn {
            server,
            session_id: session_id.clone(),
            window_id: window_id.clone(),
            dock_block_id,
            master_block_id: master_block_id.clone(),
            instance_id: uuid::Uuid::new_v4().to_string(),
            pid: std::process::id(),
        };
        match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .and_then(|runtime| runtime.block_on(inspect(check_in)))
        {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("askhuman rex-child-dock: {error}");
                1
            }
        }
    }

    const QUERY_COLORS: &str = "\x1b]11;?\x07\x1b]10;?\x07";

    struct Terminal {
        saved: libc::termios,
        input_flags: libc::c_int,
        output_flags: libc::c_int,
        input: AsyncFd<File>,
        output: AsyncFd<File>,
    }

    impl Terminal {
        async fn enter() -> io::Result<Self> {
            use libc::{STDIN_FILENO as IN, STDOUT_FILENO as OUT};
            let stdin = File::from(io::stdin().as_fd().try_clone_to_owned()?);
            let stdout = File::from(io::stdout().as_fd().try_clone_to_owned()?);
            // SAFETY: each AsyncFd owns its descriptor until deregistration. Both sides
            // of a PTY can share file status flags, so save both before changing either.
            let guard = unsafe {
                let mut saved = std::mem::zeroed();
                let input_flags = libc::fcntl(IN, libc::F_GETFL);
                let output_flags = libc::fcntl(OUT, libc::F_GETFL);
                if input_flags < 0 || output_flags < 0 || libc::tcgetattr(IN, &mut saved) < 0 {
                    return Err(io::Error::last_os_error());
                }
                let guard = Self {
                    saved,
                    input_flags,
                    output_flags,
                    input: AsyncFd::register_with_interest(stdin, Interest::READABLE)?,
                    output: AsyncFd::register_with_interest(stdout, Interest::WRITABLE)?,
                };
                let mut raw = saved;
                libc::cfmakeraw(&mut raw);
                if libc::tcsetattr(IN, libc::TCSANOW, &raw) < 0
                    || libc::fcntl(IN, libc::F_SETFL, input_flags | libc::O_NONBLOCK) < 0
                    || libc::fcntl(OUT, libc::F_SETFL, output_flags | libc::O_NONBLOCK) < 0
                {
                    return Err(io::Error::last_os_error());
                }
                guard
            };
            guard
                .write("\x1b[?1049h\x1b[?25l\x1b[?1003h\x1b[?1006h")
                .await?;
            guard.write(QUERY_COLORS).await?;
            Ok(guard)
        }

        async fn write(&self, text: &str) -> io::Result<()> {
            let mut bytes = text.as_bytes();
            while !bytes.is_empty() {
                let n = self
                    .output
                    .async_io(Interest::WRITABLE, |mut file| file.write(bytes))
                    .await?;
                if n == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                bytes = &bytes[n..];
            }
            Ok(())
        }

        fn size(&self) -> io::Result<(usize, usize)> {
            let mut size: libc::winsize = unsafe { std::mem::zeroed() };
            if unsafe { libc::ioctl(libc::STDIN_FILENO, libc::TIOCGWINSZ, &mut size) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok((size.ws_col.into(), size.ws_row.into()))
        }

        // Repaint changed lines only, including any rows removed by filtering.
        // Skip `\x1b[2J` on SIGWINCH resizes so static rows never flash blank; when `previous`
        // is empty we unconditionally repaint every row up to `height`.
        async fn draw(
            &self,
            previous: &[String],
            lines: &[String],
            height: usize,
            clear_screen: bool,
        ) -> io::Result<()> {
            let mut changes = String::new();
            if clear_screen {
                changes.push_str("\x1b[0m\x1b[2J");
            }
            let full = previous.is_empty();
            let total = lines
                .len()
                .max(previous.len())
                .max(if full { height } else { 0 });
            for i in 0..total {
                if full || previous.get(i) != lines.get(i) {
                    changes.push_str(&format!("\x1b[{};1H\x1b[0m\x1b[K", i + 1));
                    if let Some(line) = lines.get(i) {
                        changes.push_str(line);
                    }
                }
            }
            if !changes.is_empty() {
                changes.push_str("\x1b[0m");
                self.write(&changes).await?;
            }
            Ok(())
        }
    }

    impl Drop for Terminal {
        fn drop(&mut self) {
            unsafe {
                libc::fcntl(libc::STDIN_FILENO, libc::F_SETFL, self.input_flags);
                libc::fcntl(libc::STDOUT_FILENO, libc::F_SETFL, self.output_flags);
            }
            let mut out = self.output.get_ref();
            let _ = out.write_all(b"\x1b[0m\x1b[?1006l\x1b[?1003l\x1b[?25h\x1b[?1049l");
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.saved);
            }
        }
    }

    async fn inspect(check_in: DockCheckIn) -> io::Result<()> {
        let mut hangup = signal(SignalKind::hangup())?;
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            _ = hangup.recv() => Ok(()),
            _ = terminate.recv() => Ok(()),
            result = connected(check_in) => result,
        }
    }

    type Link = (
        MessageReader<BufReader<transport::OwnedReadHalf>>,
        transport::OwnedWriteHalf,
    );

    async fn check_in(stream: transport::Stream, info: &DockCheckIn) -> io::Result<Option<Link>> {
        let (reader, mut writer) = stream.into_split();
        let mut daemon = MessageReader::new(BufReader::new(reader));
        write_msg(
            &mut writer,
            &ClientMsg::RexDock {
                frame: Up::CheckIn(info.clone()),
            },
        )
        .await?;
        match daemon.read::<ServerMsg>().await? {
            Some(ServerMsg::RexDock {
                frame: Down::Welcome,
            }) => Ok(Some((daemon, writer))),
            Some(ServerMsg::RexDock { frame: Down::Close }) => Ok(None),
            None => Err(io::ErrorKind::UnexpectedEof.into()),
            _ => Err(io::Error::other("expected Rex dock welcome")),
        }
    }

    // Watch the directory before connecting. Publication replaces the socket inode.
    // Use the same EVFILT_VNODE backend as notify::KqueueWatcher without switching
    // unrelated macOS watchers away from their filename-aware FSEvents backend.
    #[cfg(target_os = "macos")]
    fn successor_watcher(dir: &std::path::Path) -> io::Result<AsyncFd<kqueue::Watcher>> {
        let mut watcher = kqueue::Watcher::new()?;
        watcher.add_filename(
            dir,
            kqueue::EventFilter::EVFILT_VNODE,
            kqueue::FilterFlag::NOTE_WRITE,
        )?;
        watcher.watch()?;
        // SAFETY: Watcher owns the same kqueue descriptor until AsyncFd drops it.
        unsafe {
            Ok(AsyncFd::register_with_interest(
                watcher,
                Interest::READABLE,
            )?)
        }
    }

    #[cfg(target_os = "macos")]
    async fn reconnect(info: &DockCheckIn) -> io::Result<Option<Link>> {
        let watcher = successor_watcher(&crate::paths::config_dir())?;
        wait_for_successor(
            info,
            async || {
                let mut ready = watcher.readable().await?;
                // Consume the single coalesced directory event, then recheck even on an error.
                let _ = watcher.get_ref().poll(None);
                ready.clear_ready();
                Ok(())
            },
            crate::client::connect_stream,
        )
        .await
    }

    #[cfg(any(not(target_os = "macos"), test))]
    fn successor_event(event: notify::Result<notify::Event>) -> bool {
        use crate::daemon::config_watch::is_file_change;
        use notify::Watcher;
        let Ok(e) = event else { return true };
        e.need_rescan()
            || is_file_change(&e, "daemon.sock")
            || is_file_change(&e, "daemon.json")
            // A directory vnode event may omit or misidentify the changed child.
            || (notify::RecommendedWatcher::kind() == notify::WatcherKind::Kqueue
                && !matches!(e.kind, notify::EventKind::Access(_)))
    }

    #[cfg(not(target_os = "macos"))]
    async fn reconnect(info: &DockCheckIn) -> io::Result<Option<Link>> {
        use notify::{RecursiveMode, Watcher};
        // Subscribe before the first connect so a fast exec cannot race the socket publication.
        let ready = std::sync::Arc::new(Notify::new());
        let notify = ready.clone();
        // RecommendedWatcher is notify::KqueueWatcher on the BSDs.
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if successor_event(event) {
                    notify.notify_one();
                }
            })
            .map_err(io::Error::other)?;
        watcher
            .watch(&crate::paths::config_dir(), RecursiveMode::NonRecursive)
            .map_err(io::Error::other)?;
        wait_for_successor(
            info,
            async || {
                ready.notified().await;
                Ok(())
            },
            crate::client::connect_stream,
        )
        .await
    }

    async fn wait_for_successor(
        info: &DockCheckIn,
        mut wait: impl AsyncFnMut() -> io::Result<()>,
        mut connect: impl AsyncFnMut() -> io::Result<transport::Stream>,
    ) -> io::Result<Option<Link>> {
        use io::ErrorKind::{ConnectionRefused, NotFound};
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                match connect().await {
                    Ok(stream) => return check_in(stream, info).await,
                    Err(e) if matches!(e.kind(), NotFound | ConnectionRefused) => wait().await?,
                    Err(e) => return Err(e),
                }
            }
        })
        .await?
    }

    // The successor normally owns recovery, but it may never have started.
    #[cfg(target_os = "macos")]
    fn recover_detached(info: &DockCheckIn, snapshot: DockSnapshot) {
        let children: Vec<_> = snapshot
            .items
            .into_iter()
            .map(|item| item.block_id)
            .collect();
        if let Err(e) = super::super::layout::recover_on_dock_disconnect(
            info.server.as_deref(),
            &info.session_id,
            &info.window_id,
            &info.master_block_id,
            &children,
        ) {
            eprintln!("Cannot recover detached Rex children: {e}");
        }
    }

    async fn connected(info: DockCheckIn) -> io::Result<()> {
        let (mut daemon, mut writer) =
            match check_in(crate::client::connect_stream().await?, &info).await {
                Ok(Some(link)) => link,
                Ok(None) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
                Err(e) => return Err(e),
            };

        let mut resize = signal(SignalKind::window_change())?;
        let terminal = Terminal::enter().await?;
        let mut buf = [0; 4096];
        let mut decoder = Decoder::default();
        let mut view = Inspector::default();
        view.resize(terminal.size()?);
        let mut first_resize = true;
        let mut first_draw = true;
        let mut previous = Vec::new();
        let mut next_tick = Instant::now();
        let mut dismiss = Instant::now();
        let mut esc_deadline: Option<Instant> = None;

        loop {
            tokio::select! {
                message = daemon.read::<ServerMsg>() => match message? {
                    None | Some(ServerMsg::RexDock { frame: Down::Close }) => return Ok(()),
                    Some(ServerMsg::RexDock { frame: Down::State(snapshot) }) => {
                        if snapshot.handoff {
                            // Keep the same PTY, filters and rendered rows while the daemon replaces itself.
                            match reconnect(&info).await {
                                Ok(Some(link)) => (daemon, writer) = link,
                                Ok(None) => return Ok(()),
                                Err(e) => {
                                    drop(terminal);
                                    eprintln!("Cannot reconnect Rex dock: {e}");
                                    #[cfg(target_os = "macos")]
                                    recover_detached(&info, snapshot);
                                    return Ok(());
                                }
                            }
                            continue;
                        }
                        if view.working == 0 {
                            next_tick = Instant::now() + FRAME_TIME;
                        }
                        if snapshot.toast.is_some() {
                            dismiss = Instant::now() + Duration::from_secs(3);
                        }
                        view.update(snapshot);
                    }
                    _ => continue,
                },
                n = terminal.input.async_io(Interest::READABLE, |mut file| file.read(&mut buf)) => {
                    let n = n?;
                    if n == 0 {
                        return Ok(());
                    }
                    for event in decoder.feed(&buf[..n]) {
                        if let Some(frame) = view.handle(event) {
                            write_msg(&mut writer, &ClientMsg::RexDock { frame }).await?;
                        }
                    }
                    esc_deadline = decoder
                        .has_pending_esc()
                        .then(|| Instant::now() + Duration::from_millis(20));
                }
                _ = sleep_until(esc_deadline.unwrap_or(next_tick)), if esc_deadline.is_some() => {
                    esc_deadline = None;
                    if let Some(event) = decoder.flush_pending_esc() {
                        if let Some(frame) = view.handle(event) {
                            write_msg(&mut writer, &ClientMsg::RexDock { frame }).await?;
                        }
                    }
                }
                _ = resize.recv() => {
                    if first_resize && (view.bg.is_none() || view.fg.is_none()) {
                        terminal.write(QUERY_COLORS).await?;
                    }
                    first_resize = false;
                    view.resize(terminal.size()?);
                    previous.clear();
                }
                _ = sleep_until(next_tick), if view.working > 0 => {
                    view.spin = (view.spin + 1) % SPINNER.len();
                    next_tick = Instant::now() + FRAME_TIME;
                }
                _ = sleep_until(dismiss), if view.snapshot.toast.is_some() => {
                    view.snapshot.toast = None;
                }
            }
            let lines = view.render();
            terminal
                .draw(&previous, &lines, view.height, first_draw)
                .await?;
            first_draw = false;
            previous = lines;
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Input {
        Hover(usize, usize),
        Click(usize, usize),
        Wheel(usize, usize, isize),
        Step(isize),
        Number(usize),
        Toggle,
        Collapse,
        Cycle,
        Background(Rgb),
        Foreground(Rgb),
    }

    #[derive(Default)]
    struct Decoder(Vec<u8>);

    impl Decoder {
        fn has_pending_esc(&self) -> bool {
            self.0 == [0x1b]
        }

        fn flush_pending_esc(&mut self) -> Option<Input> {
            if self.0 == [0x1b] {
                self.0.clear();
                Some(Input::Collapse)
            } else {
                None
            }
        }

        // Mouse reports, arrow keys and OSC replies share stdin and can straddle reads.
        fn feed(&mut self, bytes: &[u8]) -> Vec<Input> {
            self.0.extend_from_slice(bytes);
            let mut rest = self.0.as_slice();
            let mut events = Vec::new();
            while let Some(&first) = rest.first() {
                let (len, event) = match rest {
                    [0x1b] => break,
                    [0x1b, b'[', data @ ..] => {
                        let Some(end) = data.iter().position(|b| (0x40..=0x7e).contains(b)) else {
                            break;
                        };
                        let event = match &data[..=end] {
                            b"A" => Some(Input::Step(-1)),
                            b"B" => Some(Input::Step(1)),
                            [b'<', fields @ .., b'M'] => parse_mouse(fields),
                            _ => None,
                        };
                        (end + 3, event)
                    }
                    [0x1b, b']', data @ ..] => {
                        let Some(end) = data.iter().position(|&b| b == 7 || b == 0x1b) else {
                            break;
                        };
                        if data[end] == 0x1b && data.len() == end + 1 {
                            break;
                        }
                        let terminator = if data[end..].starts_with(b"\x1b\\") {
                            2
                        } else {
                            1
                        };
                        (end + 2 + terminator, parse_color(&data[..end]))
                    }
                    _ => (
                        1,
                        match first {
                            b'k' => Some(Input::Step(-1)),
                            b'j' => Some(Input::Step(1)),
                            b'1'..=b'9' => Some(Input::Number((first - b'1') as usize)),
                            b'\r' | b'\n' | b' ' => Some(Input::Toggle),
                            b'\t' => Some(Input::Cycle),
                            _ => None,
                        },
                    ),
                };
                events.extend(event);
                rest = &rest[len..];
            }
            self.0.drain(..self.0.len() - rest.len());
            events
        }
    }

    fn parse_mouse(fields: &[u8]) -> Option<Input> {
        let mut parts = std::str::from_utf8(fields).ok()?.split(';');
        let btn: u8 = parts.next()?.parse().ok()?;
        let x = parts.next()?.parse().ok()?;
        let y = parts.next()?.parse().ok()?;
        match btn {
            64 => Some(Input::Wheel(x, y, -1)),
            65 => Some(Input::Wheel(x, y, 1)),
            _ if btn & 32 != 0 => Some(Input::Hover(x, y)),
            _ if btn & 3 == 0 => Some(Input::Click(x, y)),
            _ => None,
        }
    }

    fn parse_color(reply: &[u8]) -> Option<Input> {
        let (kind, rgb) = std::str::from_utf8(reply).ok()?.split_once(";rgb:")?;
        let mut fields = rgb.split('/');
        let mut component = || {
            let s = fields.next()?;
            if !(1..=4).contains(&s.len()) {
                return None;
            }
            let value = u32::from_str_radix(s, 16).ok()?;
            let max = (1u32 << (s.len() * 4)) - 1;
            Some(((value * 255 + max / 2) / max) as u8)
        };
        let color = Rgb(component()?, component()?, component()?);
        match kind {
            "10" => Some(Input::Foreground(color)),
            "11" => Some(Input::Background(color)),
            _ => None,
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    enum Filter {
        #[default]
        All,
        Working,
        Attention,
    }

    impl Filter {
        fn matches(self, status: DockStatus) -> bool {
            match self {
                Self::All => true,
                Self::Working => status == DockStatus::Working,
                Self::Attention => matches!(
                    status,
                    DockStatus::WaitingHuman | DockStatus::WaitingSupervisor | DockStatus::Error
                ),
            }
        }

        fn next(self) -> Self {
            match self {
                Self::All => Self::Working,
                Self::Working => Self::Attention,
                Self::Attention => Self::All,
            }
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    struct TreeRow {
        index: usize,
        guide: String,
    }

    fn build_tree_rows(items: &[DockItem], filter: Filter) -> Vec<TreeRow> {
        let mut blocks = HashMap::new();
        let mut sessions = HashMap::new();
        for (i, item) in items.iter().enumerate() {
            blocks.insert(&item.block_id, i);
            if let Some(id) = &item.session_id {
                sessions.insert(id, i);
            }
        }
        let root = items.len();
        let parents: Vec<_> = items
            .iter()
            .map(|item| {
                item.parent_block_id
                    .as_ref()
                    .and_then(|id| blocks.get(id))
                    .or_else(|| {
                        item.parent_session_id
                            .as_ref()
                            .and_then(|id| sessions.get(id))
                    })
                    .copied()
                    .unwrap_or(root)
            })
            .collect();

        // Mark the path to every match before deciding which siblings need a continuation.
        let mut keep = vec![false; root];
        for (mut i, item) in items.iter().enumerate() {
            if filter.matches(item.status) {
                while i != root && !keep[i] {
                    keep[i] = true;
                    i = parents[i];
                }
            }
        }
        let mut children = vec![Vec::new(); root + 1];
        for (index, parent) in parents.into_iter().enumerate() {
            if keep[index] {
                children[parent].push(index);
            }
        }

        fn visit(
            children: &[Vec<usize>],
            parent: usize,
            path: &mut Vec<bool>,
            rows: &mut Vec<TreeRow>,
        ) {
            let siblings = &children[parent];
            for (pos, &index) in siblings.iter().enumerate() {
                let more = pos + 1 < siblings.len();
                let mut guide = String::new();
                if let [_, ancestors @ ..] = path.as_slice() {
                    for &continues in &ancestors[ancestors.len().saturating_sub(2)..] {
                        guide.push_str(if continues { "│  " } else { "   " });
                    }
                    guide.push_str(if more { "├─ " } else { "└─ " });
                }
                rows.push(TreeRow { index, guide });
                path.push(more);
                visit(children, index, path, rows);
                path.pop();
            }
        }
        let mut rows = Vec::new();
        visit(&children, root, &mut Vec::new(), &mut rows);
        rows
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Target {
        Filter(Filter),
        ToggleDetail,
        Row(usize),
    }

    struct ToggleButton {
        label: &'static str,
        start: usize,
    }

    struct Pill {
        filter: Filter,
        label: String,
        start: usize,
    }

    #[derive(Default)]
    struct Inspector {
        snapshot: DockSnapshot,
        rows: Vec<TreeRow>,
        filter: Filter,
        working: usize,
        attention: usize,
        width: usize,
        height: usize,
        offset: usize,
        pointer: Option<(usize, usize)>,
        fg: Option<Rgb>,
        bg: Option<Rgb>,
        spin: usize,
    }

    impl Inspector {
        fn update(&mut self, mut snapshot: DockSnapshot) {
            let reveal = self.snapshot.active_block_id != snapshot.active_block_id
                || self.snapshot.detail_open != snapshot.detail_open
                || self.active().is_some_and(|i| self.visible().contains(&i));
            self.working = 0;
            self.attention = 0;
            for item in &mut snapshot.items {
                item.label.retain(|c| !c.is_control());
                self.working += usize::from(Filter::Working.matches(item.status));
                self.attention += usize::from(Filter::Attention.matches(item.status));
            }
            if let Some(toast) = &mut snapshot.toast {
                toast.retain(|c| !c.is_control());
            } else {
                // The daemon takes each toast once. A status update needn't dismiss it.
                snapshot.toast = self.snapshot.toast.take();
            }
            self.snapshot = snapshot;
            self.rows = build_tree_rows(&self.snapshot.items, self.filter);
            self.scroll_into_view(reveal);
        }

        fn resize(&mut self, (width, height): (usize, usize)) {
            self.width = width;
            self.height = height;
            self.pointer = None;
            self.scroll_into_view(true);
        }

        fn set_filter(&mut self, filter: Filter) {
            self.filter = filter;
            self.rows = build_tree_rows(&self.snapshot.items, filter);
            self.offset = 0;
            self.scroll_into_view(true);
        }

        fn capacity(&self) -> usize {
            self.height
                .saturating_sub(2 + usize::from(self.snapshot.toast.is_some()))
        }

        fn visible(&self) -> std::ops::Range<usize> {
            self.offset..self.rows.len().min(self.offset + self.capacity())
        }

        fn active(&self) -> Option<usize> {
            let id = self.snapshot.active_block_id.as_ref()?;
            self.rows
                .iter()
                .position(|r| &self.snapshot.items[r.index].block_id == id)
        }

        fn scroll_into_view(&mut self, reveal: bool) {
            let count = self.capacity();
            self.offset = self.offset.min(self.rows.len().saturating_sub(count));
            if reveal && count > 0 {
                if let Some(index) = self.active() {
                    self.offset = self.offset.clamp((index + 1).saturating_sub(count), index);
                }
            }
        }

        fn header_left_edge(&self) -> usize {
            width(TITLE) + 3 + self.snapshot.items.len().to_string().len()
        }

        // Dedicated header collapse/expand button always takes priority on the right edge.
        fn toggle_button(&self) -> Option<ToggleButton> {
            let label = if self.snapshot.detail_open {
                " 收起 ▴ "
            } else {
                " 展开 ▾ "
            };
            let len = width(label);
            let left = self.header_left_edge();
            if self.width < left + len + 2 {
                return None;
            }
            Some(ToggleButton {
                label,
                start: self.width - len,
            })
        }

        // All terminal coordinates, including pill starts, are one-based.
        fn pills(&self) -> Vec<Pill> {
            let mut pills = Vec::new();
            let mut right = self
                .toggle_button()
                .map_or(self.width, |b| b.start.saturating_sub(2));
            let left = self.header_left_edge();
            let mut labels = [
                (Filter::All, " 全部 ".to_owned()),
                (Filter::Working, format!(" 运行 {} ", self.working)),
                (Filter::Attention, format!(" 待处理 {} ", self.attention)),
            ];
            // Keep the current filter visible when Tab reaches a pill that did not fit.
            labels.sort_by_key(|(filter, _)| *filter != self.filter);
            for (filter, label) in labels {
                let len = width(&label);
                if right < left + len + 2 {
                    continue;
                }
                right -= len + 1;
                pills.push(Pill {
                    filter,
                    label,
                    start: 0,
                });
            }
            pills.sort_by_key(|p| p.filter as u8);
            for pill in &mut pills {
                pill.start = right + 1;
                right += width(&pill.label) + 1;
            }
            pills
        }

        fn hit(&self, x: usize, y: usize) -> Option<Target> {
            if x == 0 || x > self.width {
                return None;
            }
            if y == 1 {
                if let Some(btn) = self.toggle_button() {
                    if (btn.start..btn.start + width(btn.label)).contains(&x) {
                        return Some(Target::ToggleDetail);
                    }
                }
                return self
                    .pills()
                    .iter()
                    .find(|p| (p.start..p.start + width(&p.label)).contains(&x))
                    .map(|p| Target::Filter(p.filter));
            }
            self.visible().nth(y.checked_sub(3)?).map(Target::Row)
        }

        fn toggle_detail(&self) -> Option<Up> {
            if self.snapshot.detail_open {
                return Some(Up::Collapse);
            }
            let block_id = self
                .snapshot
                .active_block_id
                .as_ref()
                .filter(|id| self.snapshot.items.iter().any(|item| &item.block_id == *id))
                .cloned()
                .or_else(|| {
                    self.rows
                        .first()
                        .map(|r| self.snapshot.items[r.index].block_id.clone())
                })
                .or_else(|| self.snapshot.items.first().map(|i| i.block_id.clone()))?;
            Some(Up::Select { block_id })
        }

        fn handle(&mut self, event: Input) -> Option<Up> {
            match event {
                Input::Background(color) => self.bg = Some(color),
                Input::Foreground(color) => self.fg = Some(color),
                Input::Hover(x, y) => self.pointer = Some((x, y)),
                Input::Wheel(x, y, step) => {
                    self.offset = self
                        .offset
                        .saturating_add_signed(step)
                        .min(self.rows.len().saturating_sub(self.capacity()));
                    self.pointer = Some((x, y));
                }
                Input::Click(x, y) => match self.hit(x, y)? {
                    Target::Filter(filter) => self.set_filter(filter),
                    Target::ToggleDetail => return self.toggle_detail(),
                    Target::Row(index) => return self.select(index),
                },
                Input::Cycle => self.set_filter(self.filter.next()),
                Input::Number(n) => return self.select(self.visible().nth(n)?),
                Input::Toggle => return self.toggle_detail(),
                Input::Collapse => {
                    return self.snapshot.detail_open.then_some(Up::Collapse);
                }
                Input::Step(step) => {
                    let index = match self.active() {
                        Some(index) => index.checked_add_signed(step)?,
                        None if step < 0 => self.rows.len().checked_sub(1)?,
                        None => 0,
                    };
                    return self.select(index);
                }
            };
            None
        }

        fn select(&self, index: usize) -> Option<Up> {
            let item = &self.snapshot.items[self.rows.get(index)?.index];
            // Idempotent row selection: clicking/double-clicking an already expanded active row
            // never collapses the detail slot.
            if self.snapshot.detail_open
                && self.snapshot.active_block_id.as_deref() == Some(item.block_id.as_str())
            {
                return None;
            }
            Some(Up::Select {
                block_id: item.block_id.clone(),
            })
        }
    }

    // wcwidth follows LC_CTYPE. Use the system's Unicode tables without changing the
    // process locale (in particular when a test runner starts in the C locale).
    struct Utf8(libc::locale_t);

    impl Drop for Utf8 {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    libc::freelocale(self.0);
                }
            }
        }
    }

    fn cell_width(c: char) -> usize {
        if c.is_ascii() {
            return usize::from(!c.is_control());
        }
        extern "C" {
            fn wcwidth(c: libc::wchar_t) -> libc::c_int;
        }
        thread_local! {
            static UTF8: Utf8 = Utf8(unsafe {
                let mut loc = libc::newlocale(
                    libc::LC_CTYPE_MASK,
                    c"C.UTF-8".as_ptr(),
                    std::ptr::null_mut(),
                );
                if loc.is_null() {
                    loc = libc::newlocale(
                        libc::LC_CTYPE_MASK,
                        c"UTF-8".as_ptr(),
                        std::ptr::null_mut(),
                    );
                }
                loc
            });
        }
        // SAFETY: the locale lives on this thread and the previous locale is restored
        // before returning. A null locale just queries the current setting.
        UTF8.with(|locale| unsafe {
            let old = libc::uselocale(locale.0);
            let cells = wcwidth(c as libc::wchar_t);
            libc::uselocale(old);
            usize::try_from(cells).unwrap_or(1)
        })
    }

    fn width(text: &str) -> usize {
        text.chars().map(cell_width).sum()
    }

    fn clip_width(text: &str, limit: usize) -> Cow<'_, str> {
        if limit == 0 {
            return Cow::Borrowed("");
        }
        let mut used = 0;
        let mut cut = 0;
        for (i, c) in text.char_indices() {
            used += cell_width(c);
            if used > limit {
                return Cow::Owned(format!("{}…", &text[..cut]));
            }
            if used < limit {
                cut = i + c.len_utf8();
            }
        }
        Cow::Borrowed(text)
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Rgb(u8, u8, u8);

    impl Rgb {
        fn light(self) -> bool {
            let Self(r, g, b) = self;
            299 * r as u32 + 587 * g as u32 + 114 * b as u32 > 128_000
        }

        fn mix(self, other: Self, percent: u16) -> Self {
            let blend =
                |a: u8, b: u8| ((a as u16 * (100 - percent) + b as u16 * percent) / 100) as u8;
            Self(
                blend(self.0, other.0),
                blend(self.1, other.1),
                blend(self.2, other.2),
            )
        }

        fn fg(self) -> String {
            format!("\x1b[38;2;{};{};{}m", self.0, self.1, self.2)
        }

        fn bg(self) -> String {
            format!("\x1b[48;2;{};{};{}m", self.0, self.1, self.2)
        }
    }

    struct Theme {
        header: String,
        hover: String,
        active: String,
        chip: String,
        chip_hover: String,
        selected: String,
        collapse: String,
        collapse_hover: String,
        muted: String,
        guide: String,
        blue: String,
        amber: String,
        green: String,
        red: String,
    }

    impl Theme {
        fn new(bg: Option<Rgb>, fg: Option<Rgb>) -> Self {
            let light = bg
                .map(Rgb::light)
                .unwrap_or_else(|| fg.is_some_and(|c| !c.light()));
            let bg = bg.unwrap_or(if light {
                Rgb(250, 250, 250)
            } else {
                Rgb(25, 26, 29)
            });
            let fg = fg.unwrap_or(if light {
                Rgb(28, 30, 33)
            } else {
                Rgb(234, 235, 238)
            });
            let [blue, amber, green, red] = if light {
                [
                    Rgb(24, 94, 196),
                    Rgb(153, 89, 6),
                    Rgb(24, 124, 80),
                    Rgb(195, 52, 57),
                ]
            } else {
                [
                    Rgb(110, 173, 255),
                    Rgb(244, 185, 87),
                    Rgb(97, 203, 149),
                    Rgb(255, 122, 126),
                ]
            };
            Self {
                header: bg.mix(fg, 4).bg(),
                hover: bg.mix(fg, 8).bg(),
                active: bg.mix(blue, 17).bg(),
                chip: bg.mix(fg, 10).bg(),
                chip_hover: bg.mix(fg, 18).bg(),
                selected: bg.mix(blue, 21).bg(),
                collapse: bg.mix(fg, 13).bg(),
                collapse_hover: bg.mix(blue, 25).bg(),
                muted: bg.mix(fg, 65).fg(),
                guide: bg.mix(fg, 38).fg(),
                blue: blue.fg(),
                amber: amber.fg(),
                green: green.fg(),
                red: red.fg(),
            }
        }
    }

    // Account for cells independently of SGR bytes. Reserve the right edge before
    // clipping labels so a wide character never pushes a badge onto the next line.
    struct Line {
        text: String,
        left: usize,
    }

    impl Line {
        fn new(width: usize, bg: &str) -> Self {
            Self {
                text: bg.into(),
                left: width,
            }
        }

        fn add(&mut self, style: &str, text: &str, reserve: usize) {
            let part = clip_width(text, self.left.saturating_sub(reserve));
            self.left -= width(&part);
            self.text.push_str(style);
            self.text.push_str(&part);
        }

        fn pad_to(&mut self, left: usize) {
            self.text
                .extend(std::iter::repeat_n(' ', self.left.saturating_sub(left)));
            self.left = self.left.min(left);
        }

        fn finish(mut self) -> String {
            self.pad_to(0);
            self.text
        }
    }

    const TITLE: &str = "  子会话";
    const FRAME_TIME: Duration = Duration::from_millis(120);
    const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

    fn agent_label(agent: &str) -> &'static str {
        match agent {
            "codex" => "Codex",
            "claude" => "Claude",
            "antigravity" | "agy" => "Agy",
            "pi" => "Pi",
            "grok" => "Grok",
            "dsh" => "DSH",
            "cursor" => "Cursor",
            _ => "",
        }
    }

    impl Inspector {
        fn header(&self, theme: &Theme, hover: Option<Target>) -> String {
            let mut line = Line::new(self.width, &theme.header);
            line.add("\x1b[1m", TITLE, 0);
            line.add("\x1b[22m", " ", 0);
            line.text.push_str(&theme.chip);
            line.add(&theme.muted, &format!(" {} ", self.snapshot.items.len()), 0);
            for pill in self.pills() {
                line.text.push_str(&theme.header);
                line.pad_to(self.width + 1 - pill.start);
                let selected = self.filter == pill.filter;
                line.text
                    .push_str(if hover == Some(Target::Filter(pill.filter)) {
                        &theme.chip_hover
                    } else if selected {
                        &theme.selected
                    } else {
                        &theme.chip
                    });
                line.add(
                    if selected { &theme.blue } else { "\x1b[39m" },
                    &pill.label,
                    0,
                );
            }
            if let Some(btn) = self.toggle_button() {
                line.text.push_str(&theme.header);
                line.pad_to(self.width + 1 - btn.start);
                let hovered = hover == Some(Target::ToggleDetail);
                line.text.push_str(if hovered {
                    &theme.collapse_hover
                } else {
                    &theme.collapse
                });
                line.add(if hovered { &theme.blue } else { "\x1b[39m" }, btn.label, 0);
            }
            line.text.push_str(&theme.header);
            line.finish()
        }

        fn row(&self, index: usize, theme: &Theme, hover: bool, scrollbar: Option<bool>) -> String {
            let row = &self.rows[index];
            let item = &self.snapshot.items[row.index];
            let expanded = self.snapshot.detail_open;
            let active = expanded && self.snapshot.active_block_id.as_ref() == Some(&item.block_id);
            let mut line = Line::new(
                self.width,
                if active {
                    &theme.active
                } else if hover {
                    &theme.hover
                } else {
                    "\x1b[49m"
                },
            );
            if active {
                line.add(&theme.blue, "▎ ", 0);
            } else if hover {
                line.add(&theme.guide, "▎ ", 0);
            } else {
                line.add("", "  ", 0);
            }

            let (color, badge) = match item.status {
                DockStatus::Working => (&theme.blue, format!("{} 运行中", SPINNER[self.spin])),
                DockStatus::WaitingSupervisor => (&theme.amber, "◆ 待主复".into()),
                DockStatus::WaitingHuman => (&theme.amber, "◆ 待你确认".into()),
                DockStatus::Done => (&theme.green, "✓ 已完成".into()),
                DockStatus::Error => (&theme.red, "✕ 异常".into()),
                DockStatus::Idle => (&theme.muted, "· 空闲".into()),
            };
            let cue = match (hover, expanded, active) {
                (false, _, _) | (true, true, true) => "",
                (true, false, _) => " 展开›",
                (true, true, false) => " ›",
            };
            let agent = agent_label(&item.agent);
            let prefix = if self.width >= 36 && !agent.is_empty() {
                format!("{agent} · ")
            } else {
                String::new()
            };
            let suffix = if self.width >= 50 && item.detached_supervision {
                " · 独立"
            } else {
                ""
            };
            let tail = width(&badge) + width(cue) + 1;
            let reserve = tail + 1 + width(suffix);
            let guide_cells = line.left.saturating_sub(reserve + width(&prefix) + 2) / 3 * 3;
            let skip = row.guide.chars().count().saturating_sub(guide_cells);
            let guide: String = row.guide.chars().skip(skip).collect();
            line.add(&theme.guide, &guide, reserve);
            line.add(&theme.muted, &prefix, reserve);
            line.add(
                if active { "\x1b[39;1m" } else { "\x1b[39m" },
                &item.label,
                reserve,
            );
            line.text.push_str("\x1b[22m");
            line.add(&theme.muted, suffix, tail);
            line.pad_to(tail);
            line.add(color, &badge, 0);
            line.add(&theme.muted, cue, 0);
            match scrollbar {
                Some(true) => line.add(&theme.muted, "┃", 0),
                Some(false) => line.add(&theme.guide, "│", 0),
                None => {}
            }
            line.finish()
        }

        fn render(&self) -> Vec<String> {
            let theme = Theme::new(self.bg, self.fg);
            let hover = self.pointer.and_then(|(x, y)| self.hit(x, y));
            let mut lines = vec![self.header(&theme, hover), String::new()];
            let visible = self.visible();
            let capacity = self.capacity();
            let overflow = capacity > 0 && self.rows.len() > capacity;
            let (thumb_top, thumb_end) = if overflow {
                let thumb_h = ((capacity * capacity) / self.rows.len()).max(1);
                let max_scroll = self.rows.len().saturating_sub(capacity).max(1);
                let top = ((capacity - thumb_h) * self.offset + max_scroll / 2) / max_scroll;
                (top, top + thumb_h)
            } else {
                (0, 0)
            };
            for (vis_idx, i) in visible.enumerate() {
                let scrollbar = overflow.then_some((thumb_top..thumb_end).contains(&vis_idx));
                lines.push(self.row(i, &theme, hover == Some(Target::Row(i)), scrollbar));
            }
            if let Some(toast) = self.snapshot.toast.as_deref() {
                let target_len = self.height.saturating_sub(1);
                while lines.len() < target_len {
                    lines.push(String::new());
                }
                lines.push(format!(
                    "\x1b[49m{}{}",
                    theme.muted,
                    clip_width(&format!("  {toast}"), self.width)
                ));
            }
            lines.truncate(self.height);
            lines
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[cfg(target_os = "macos")]
        #[tokio::test]
        async fn handoff_waits_on_kernel_vnode_events() {
            let dir = tempfile::tempdir().unwrap();
            let _: AsyncFd<kqueue::Watcher> = successor_watcher(dir.path()).unwrap();
        }

        #[test]
        fn handoff_rechecks_after_a_rescan_or_watcher_error() {
            use notify::event::{Event, EventKind, Flag};
            let rescan = Event::new(EventKind::Other)
                .add_path("config".into())
                .set_flag(Flag::Rescan);
            assert!(successor_event(Ok(rescan)));
            assert!(successor_event(Err(notify::Error::generic("watch lost"))));
            for name in ["daemon.sock", "daemon.json"] {
                assert!(successor_event(Ok(
                    Event::new(EventKind::Any).add_path(name.into())
                )));
            }
            assert!(!successor_event(Ok(Event::new(EventKind::Access(
                notify::event::AccessKind::Read
            ))
            .add_path("daemon.json".into()))));
        }

        #[tokio::test(start_paused = true)]
        async fn handoff_checks_in_on_publication_and_honors_close_and_timeout() {
            let info = DockCheckIn {
                server: None,
                session_id: "session".into(),
                window_id: "tab".into(),
                dock_block_id: "dock".into(),
                master_block_id: "master".into(),
                instance_id: "pane".into(),
                pid: std::process::id(),
            };
            let ready = Notify::new();
            let wait = async || {
                ready.notified().await;
                Ok(())
            };
            for reply in [Down::Welcome, Down::Close] {
                let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
                let mut attempts = [
                    Err(io::ErrorKind::ConnectionRefused.into()),
                    transport::Stream::from_std_unix(client),
                ]
                .into_iter();
                let mut server = BufReader::new(transport::Stream::from_std_unix(server).unwrap());
                let (result, ()) = tokio::join!(
                    wait_for_successor(&info, wait, async || attempts.next().unwrap()),
                    async {
                        ready.notify_one();
                        assert!(matches!(crate::ipc::read_msg(&mut server).await.unwrap(),
                            Some(ClientMsg::RexDock { frame: Up::CheckIn(sent) }) if sent == info));
                        write_msg(
                            server.get_mut(),
                            &ServerMsg::RexDock {
                                frame: reply.clone(),
                            },
                        )
                        .await
                        .unwrap();
                    }
                );
                assert_eq!(result.unwrap().is_some(), reply == Down::Welcome);
            }
            let result =
                wait_for_successor(&info, wait, async || Err(io::ErrorKind::NotFound.into())).await;
            assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::TimedOut));
        }

        #[test]
        fn old_snapshots_do_not_request_handoff() {
            let legacy = serde_json::json!({"type":"state","items":[],"detailOpen":false});
            let frame = serde_json::from_value::<Down>(legacy.clone()).unwrap();
            assert_eq!(frame, Down::State(DockSnapshot::default()));
            assert_eq!(serde_json::to_value(frame).unwrap(), legacy);
        }

        fn item(id: &str, parent: Option<&str>, status: DockStatus) -> DockItem {
            DockItem {
                block_id: id.into(),
                session_id: Some(format!("s-{id}")),
                parent_block_id: parent.map(String::from),
                parent_session_id: None,
                launch_id: None,
                agent: "codex".into(),
                label: format!("子会话 {id}"),
                status,
                detached_supervision: false,
                depth: 0,
            }
        }

        #[test]
        fn clips_at_cell_boundaries_and_keeps_combining_marks() {
            assert_eq!(width("Rex 子会话e\u{301}"), 11);
            assert_eq!(width("└─ ▎⠋…"), 6);
            assert_eq!(clip_width("文A", 0), "");
            assert_eq!(clip_width("文A", 1), "…");
            assert_eq!(clip_width("文A", 3), "文A");
            assert_eq!(clip_width("Ae\u{301}中", 3), "Ae\u{301}…");
            assert_eq!(clip_width("甲乙丙", 4), "甲…");
        }

        #[test]
        fn tree_preserves_siblings_and_both_kinds_of_parent_links() {
            let mut grandchild = item("leaf", None, DockStatus::WaitingHuman);
            grandchild.parent_session_id = Some("s-child".into());
            let items = [
                item("top", None, DockStatus::Idle),
                grandchild,
                item("other", None, DockStatus::Done),
                item("child", Some("top"), DockStatus::Idle),
                item("sibling", Some("top"), DockStatus::Working),
            ];
            let rows = build_tree_rows(&items, Filter::All);
            let tree: Vec<_> = rows.iter().map(|r| (r.index, r.guide.as_str())).collect();
            assert_eq!(
                tree,
                [(0, ""), (3, "├─ "), (1, "│  └─ "), (4, "└─ "), (2, "")]
            );
            let rows = build_tree_rows(&items, Filter::Attention);
            let filtered: Vec<_> = rows.iter().map(|r| (r.index, r.guide.as_str())).collect();
            assert_eq!(filtered, [(0, ""), (3, "└─ "), (1, "   └─ ")]);
        }

        #[test]
        fn deep_rows_keep_their_branch_with_at_most_three_guides() {
            let rows = build_tree_rows(
                &[
                    item("a", None, DockStatus::Idle),
                    item("b", Some("a"), DockStatus::Done),
                    item("c", Some("b"), DockStatus::Idle),
                    item("d", Some("c"), DockStatus::Idle),
                    item("e", Some("d"), DockStatus::Working),
                ],
                Filter::Working,
            );
            let lengths: Vec<_> = rows.iter().map(|r| width(&r.guide)).collect();
            assert_eq!(lengths, [0, 3, 6, 9, 9]);
            assert!(rows[4].guide.ends_with("└─ "));
        }

        #[test]
        fn sgr_motion_press_release_and_wheel_survive_chunk_boundaries() {
            let mut decoder = Decoder::default();
            assert!(decoder.feed(b"\x1b[<35;12").is_empty());
            assert_eq!(decoder.feed(b";3M\x1b[<0;4;5"), [Input::Hover(12, 3)]);
            assert_eq!(
                decoder.feed(b"M\x1b[<0;4;5m\x1b[<32;4;6M"),
                [Input::Click(4, 5), Input::Hover(4, 6),]
            );
            assert_eq!(
                decoder.feed(b"\x1b[<64;1;3M\x1b[<65;1;3M"),
                [Input::Wheel(1, 3, -1), Input::Wheel(1, 3, 1),]
            );
            assert_eq!(
                decoder.feed(b"\x03\x1b[A\x1b[Bjk1\t\r "),
                [
                    Input::Step(-1),
                    Input::Step(1),
                    Input::Step(1),
                    Input::Step(-1),
                    Input::Number(0),
                    Input::Cycle,
                    Input::Toggle,
                    Input::Toggle,
                ]
            );
        }

        #[test]
        fn osc_uses_bel_or_string_terminator_and_scales_rgb_channels() {
            let mut decoder = Decoder::default();
            assert_eq!(
                decoder.feed(b"\x1b]11;rgb:0/8/f\x07\x1b]10;rgb:ffff/8080/0000\x1b"),
                [Input::Background(Rgb(0, 136, 255))]
            );
            assert_eq!(
                decoder.feed(b"\\j"),
                [Input::Foreground(Rgb(255, 128, 0)), Input::Step(1)]
            );
            assert_eq!(
                parse_color(b"10;rgb:ff/cc/00"),
                Some(Input::Foreground(Rgb(255, 204, 0)))
            );
            assert_eq!(parse_color(b"11;rgb:zz/00/00"), None);
        }

        fn plain(line: &str) -> String {
            let mut sgr = false;
            line.chars()
                .filter(|&c| {
                    if c == '\x1b' {
                        sgr = true;
                    }
                    if sgr {
                        sgr = c != 'm';
                        return false;
                    }
                    true
                })
                .collect()
        }

        fn inspector() -> Inspector {
            let mut view = Inspector::default();
            view.resize((24, 6));
            view.update(DockSnapshot {
                items: vec![
                    item("a", None, DockStatus::Working),
                    item("b", Some("a"), DockStatus::WaitingHuman),
                    item("c", None, DockStatus::Done),
                ],
                active_block_id: Some("a".into()),
                detail_open: true,
                toast: None,
                handoff: false,
            });
            view
        }

        #[test]
        fn rows_fill_the_pane_and_hitboxes_follow_the_rendered_cells() {
            let mut view = inspector();
            view.snapshot.items[1].label = "子会话e\u{301}".repeat(10);
            for cols in 1..=64 {
                view.resize((cols, 6));
                assert_eq!(view.handle(Input::Hover(cols, 4)), None);
                let lines = view.render();
                // 3 items fit directly in rows 3..=5 with no static footer hint.
                assert_eq!(lines.len(), 5);
                assert!(lines[1].is_empty());
                for i in [0, 2, 3, 4] {
                    assert_eq!(width(&plain(&lines[i])), cols);
                }
                assert_eq!(view.hit(1, 3), Some(Target::Row(0)));
                assert_eq!(view.hit(cols, 4), Some(Target::Row(1)));
                assert_eq!(view.hit(1, 5), Some(Target::Row(2)));
                assert_eq!(view.hit(1, 6), None);
                let header = plain(&lines[0]);
                for pill in view.pills() {
                    let start = header.find(&pill.label).unwrap();
                    let x = width(&header[..start]) + 1;
                    assert_eq!(view.hit(x, 1), Some(Target::Filter(pill.filter)));
                    assert_eq!(view.hit(x + width(&pill.label), 1), None);
                }
                if let Some(btn) = view.toggle_button() {
                    let start = header.find(btn.label).unwrap();
                    let x = width(&header[..start]) + 1;
                    assert_eq!(view.hit(x, 1), Some(Target::ToggleDetail));
                    assert_eq!(view.hit(x + width(btn.label), 1), None);
                }
                if cols >= 24 {
                    assert!(plain(&lines[2]).ends_with("⠋ 运行中 "));
                    assert!(plain(&lines[3]).ends_with("◆ 待你确认 › "));
                }
            }
        }

        #[test]
        fn state_updates_reveal_selection_and_preserve_a_one_shot_toast() {
            let mut view = inspector();
            view.resize((24, 5));
            let mut snapshot = view.snapshot.clone();
            snapshot.active_block_id = Some("c".into());
            snapshot.items[2].detached_supervision = true;
            snapshot.items[2].label = "Result\n\x1b[2J".into();
            snapshot.toast = Some("已完成".into());
            view.update(snapshot.clone());
            // Height 5 with toast -> capacity 2 -> reveals active row index 2 (`1..3`).
            assert_eq!(view.visible(), 1..3);
            snapshot.toast = None;
            view.update(snapshot);
            view.resize((60, 5));
            view.handle(Input::Hover(1, 4));
            let lines = view.render();
            assert_eq!(plain(&lines[4]), "  已完成");
            assert!(!lines[3].contains("\x1b[2J"));
            let selected = plain(&lines[3]);
            assert!(selected.starts_with("▎ Codex · Result"));
            assert!(selected.contains(" · 独立"));
            // Active expanded row never shows a misleading collapse cue on hover.
            assert!(!selected.contains("收起"));
            assert!(selected.ends_with("✓ 已完成┃"));
            assert!(lines[2].starts_with("\x1b[49m"));
        }

        #[test]
        fn row_clicks_are_idempotent_and_header_toggle_or_esc_collapses() {
            let mut view = inspector();
            let select = |id: &str| {
                Some(Up::Select {
                    block_id: id.into(),
                })
            };
            // Clicking or pressing number on already-active expanded row 0 ("a") is a no-op!
            assert_eq!(view.handle(Input::Click(10, 3)), None);
            assert_eq!(view.handle(Input::Number(0)), None);
            // Explicit collapse via Space/Enter, Esc, or header button.
            assert_eq!(view.handle(Input::Toggle), Some(Up::Collapse));
            assert_eq!(view.handle(Input::Collapse), Some(Up::Collapse));
            let btn_x = view.toggle_button().unwrap().start;
            assert_eq!(view.handle(Input::Click(btn_x, 1)), Some(Up::Collapse));
            // Selecting another row switches cleanly.
            assert_eq!(view.handle(Input::Step(-1)), None);
            assert_eq!(view.handle(Input::Step(1)), select("b"));
            assert_eq!(view.handle(Input::Click(24, 5)), select("c"));
            assert_eq!(view.handle(Input::Number(1)), select("b"));
            assert_eq!(view.handle(Input::Number(3)), None);
            // Filter pills + Cycle work cleanly.
            view.resize((96, 60));
            let x = view.pills()[1].start;
            assert_eq!(view.handle(Input::Click(x, 1)), None);
            assert_eq!(view.rows.len(), 1);
            assert_eq!(view.handle(Input::Cycle), None);
            assert_eq!(view.handle(Input::Click(2, 4)), select("b"));
            // When collapsed, Esc is a no-op, while the header expand button and row clicks expand.
            view.snapshot.detail_open = false;
            assert_eq!(view.handle(Input::Collapse), None);
            let expand_x = view.toggle_button().unwrap().start;
            assert_eq!(view.handle(Input::Click(expand_x, 1)), select("a"));
            assert_eq!(view.handle(Input::Toggle), select("a"));
            view.handle(Input::Hover(2, 4));
            let lines = view.render();
            assert!(plain(&lines[0]).contains(" 展开 ▾ "));
            assert!(plain(&lines[3]).ends_with(" 展开› "));
            assert!(!lines.iter().any(|l| plain(l).contains("详情已收起")));
        }

        #[test]
        fn standalone_esc_flushes_to_collapse_without_breaking_csi_sequences() {
            let mut decoder = Decoder::default();
            assert!(decoder.feed(b"\x1b").is_empty());
            assert!(decoder.has_pending_esc());
            assert_eq!(decoder.flush_pending_esc(), Some(Input::Collapse));
            assert!(!decoder.has_pending_esc());
            assert!(decoder.feed(b"\x1b").is_empty());
            assert_eq!(decoder.feed(b"[A"), [Input::Step(-1)]);
            assert!(!decoder.has_pending_esc());
        }
    }
}
