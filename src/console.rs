//! Lines on the console for work that must go on when nobody reads them any
//! more: `println!` and `eprintln!` panic once the output is closed, as by the
//! `tee` behind a pipe that Ctrl+C ends as well.

/// `println!` that never panics.
macro_rules! say {
    ($($part:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($part)*);
    }};
}

/// `eprintln!` that never panics.
macro_rules! say_error {
    ($($part:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($part)*);
    }};
}
