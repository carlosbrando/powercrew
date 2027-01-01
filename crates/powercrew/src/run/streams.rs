//! What the input and the output of a command are connected to, which decides whether it can be run twice.

use std::ptr;

/// What happens to the output when the command is run again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Output {
    /// A terminal, or the place where errors go too: what we say about it stands between the two runs.
    Explained,
    /// A file of its own, which can be cut back to the length it has now.
    File { start: i64 },
    /// Somebody may have read it already, and would take two runs for one.
    Gone,
}

impl Output {
    /// Looks at the standard output and the standard error of this process.
    pub fn look() -> Output {
        Output::of(1, 2)
    }

    fn of(out: i32, errors: i32) -> Output {
        let (Some(out_is), Some(errors_are)) = (stat(out), stat(errors)) else { return Output::Explained };
        // `/dev/null` is such a device, and so is a terminal.
        let is_device = kind(&out_is) == libc::S_IFCHR;
        if is_device || (out_is.st_dev, out_is.st_ino) == (errors_are.st_dev, errors_are.st_ino) {
            return Output::Explained;
        }
        // SAFETY: plain questions about an open file.
        let (start, flags) = unsafe { (libc::lseek(out, 0, libc::SEEK_CUR), libc::fcntl(out, libc::F_GETFL)) };
        let appends = flags == -1 || flags & libc::O_APPEND != 0;
        // What is already there after this place belongs to somebody else.
        if kind(&out_is) == libc::S_IFREG && !appends && start == out_is.st_size {
            Output::File { start }
        } else {
            Output::Gone
        }
    }

    pub fn can_be_repeated(self) -> bool {
        self != Output::Gone
    }

    /// Takes back what the command wrote, before it runs again. `false` when that is not possible.
    pub fn take_back(self) -> bool {
        self.take_back_from(1)
    }

    fn take_back_from(self, out: i32) -> bool {
        let Output::File { start } = self else { return self.can_be_repeated() };
        // SAFETY: plain calls about an open file.
        unsafe { libc::ftruncate(out, start) == 0 && libc::lseek(out, start, libc::SEEK_SET) == start }
    }
}

/// Whether the command reads something that is only there once.
pub fn has_input() -> bool {
    is_read_once(0)
}

fn is_read_once(input: i32) -> bool {
    match stat(input).map(|stat| kind(&stat)) {
        Some(libc::S_IFIFO | libc::S_IFREG) => true,
        // Some programs connect one to everything they start, and close it at once when they have nothing to say.
        Some(libc::S_IFSOCK) => !is_at_its_end(input),
        _ => false,
    }
}

fn is_at_its_end(socket: i32) -> bool {
    let mut byte = 0u8;
    // SAFETY: there is room for one byte, which stays in the socket.
    unsafe { libc::recv(socket, ptr::from_mut(&mut byte).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) == 0 }
}

fn stat(file: i32) -> Option<libc::stat> {
    // SAFETY: an all-zero `stat` is valid, and the call only fills it in.
    unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        (libc::fstat(file, &mut stat) == 0).then_some(stat)
    }
}

fn kind(stat: &libc::stat) -> libc::mode_t {
    stat.st_mode & libc::S_IFMT
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::io::{self, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;

    use super::*;

    #[test]
    fn what_was_written_to_a_file_can_be_taken_back() {
        let place = tempfile::tempdir().unwrap();
        let path = place.path().join("rows");
        let (mut file, errors) = (File::create(&path).unwrap(), File::create(place.path().join("errors")).unwrap());
        write!(file, "head,").unwrap();
        let output = Output::of(file.as_raw_fd(), errors.as_raw_fd());
        assert_eq!(output, Output::File { start: 5 });
        write!(file, "half of it").unwrap();
        assert!(output.take_back_from(file.as_raw_fd()));
        write!(file, "all").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "head,all");
    }

    #[test]
    fn what_somebody_may_have_read_cannot() {
        let place = tempfile::tempdir().unwrap();
        let path = place.path().join("log");
        fs::write(&path, "old").unwrap();
        let errors = File::create(place.path().join("errors")).unwrap();
        let (_reader, pipe) = io::pipe().unwrap();
        let (_other, socket) = UnixStream::pair().unwrap();
        let appended = File::options().append(true).open(&path).unwrap();
        let in_the_middle = File::options().write(true).open(&path).unwrap();
        for out in [pipe.as_raw_fd(), socket.as_raw_fd(), appended.as_raw_fd(), in_the_middle.as_raw_fd()] {
            let output = Output::of(out, errors.as_raw_fd());
            assert_eq!(output, Output::Gone);
            assert!(!output.can_be_repeated() && !output.take_back_from(out));
        }
    }

    #[test]
    fn a_log_with_the_errors_in_it_explains_itself() {
        let place = tempfile::tempdir().unwrap();
        let (_reader, pipe) = io::pipe().unwrap();
        let same_pipe = pipe.try_clone().unwrap();
        let log = File::options().create(true).append(true).open(place.path().join("log")).unwrap();
        let nowhere = File::options().write(true).open("/dev/null").unwrap();
        for (out, errors) in [(pipe.as_raw_fd(), same_pipe.as_raw_fd()), (log.as_raw_fd(), log.as_raw_fd())] {
            assert_eq!(Output::of(out, errors), Output::Explained);
        }
        assert_eq!(Output::of(nowhere.as_raw_fd(), log.as_raw_fd()), Output::Explained);
    }

    #[test]
    fn a_socket_is_input_until_it_is_closed_without_a_word() {
        let (mut ours, theirs) = UnixStream::pair().unwrap();
        assert!(is_read_once(theirs.as_raw_fd()), "something may still come");
        ours.write_all(b"row").unwrap();
        drop(ours);
        assert!(is_read_once(theirs.as_raw_fd()));
        let (ours, theirs) = UnixStream::pair().unwrap();
        drop(ours);
        assert!(!is_read_once(theirs.as_raw_fd()));
        assert!(!is_read_once(File::open("/dev/null").unwrap().as_raw_fd()));
    }
}
