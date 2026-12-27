use super::*;

fn read(stream: u32, offset: u64) -> FileContentsRequest {
    FileContentsRequest {
        stream_id: stream,
        index: 0,
        flags: FileContentsFlags::RANGE,
        position: offset,
        requested_size: 4,
        data_id: None,
    }
}
fn chunk(id: u32) -> FileContentsResponse<'static> {
    FileContentsResponse::new_data_response(id, vec![1; 4])
}
fn sample() -> Progress {
    let mut p = Progress::default();
    p.offer(&[
        FileDescriptor::new("a").with_file_size(12),
        FileDescriptor::new("folder").with_attributes(ClipboardFileAttributes::DIRECTORY),
    ]);
    p
}

#[test]
fn overlap_retries_and_out_of_order_reads_count_once() {
    let mut p = sample();
    let t = Instant::now();
    for (id, offset) in [(1, 8), (2, 0), (3, 2), (4, 2), (5, 4)] {
        p.request(&read(id, offset), t);
    }
    p.response(&chunk(2), t);
    let id = p.batch.id;
    assert_eq!(p.poll(t, "up").unwrap(), format!("{id} up running 4 12 1"));
    for i in [1, 3, 4] {
        p.response(&chunk(i), t);
    }
    assert!(p.poll(t, "up").is_none());
    assert_eq!(
        p.poll(t + UPDATE, "up").unwrap(),
        format!("{id} up running 10 12 1")
    );
    p.response(&chunk(5), t + UPDATE);
    assert_eq!(
        p.poll(t + UPDATE, "up").unwrap(),
        format!("{id} up finished 12 12 1")
    );
    assert!(p.poll(t + UPDATE, "up").is_none());
}
#[test]
fn unknown_size_idle_and_failure_never_invent_completion() {
    let mut p = Progress::default();
    let t = Instant::now();
    p.offer(&[FileDescriptor::new("test")]);
    p.request(&read(1, 0), t);
    p.response(&chunk(1), t);
    assert!(p.poll(t, "down").unwrap().ends_with("down running 4 ? 1"));
    assert!(p.poll(t + IDLE, "down").unwrap().contains("stopped"));
    p.request(&read(2, 0), t + IDLE);
    p.response(&FileContentsResponse::new_error(2), t + IDLE);
    assert!(p.poll(t + IDLE, "down").unwrap().contains("failed"));
}
#[test]
fn size_only_no_progress_and_64bit_offsets() {
    let mut p = Progress::default();
    let t = Instant::now();
    p.offer(&[FileDescriptor::new("test")]);
    let mut r = read(1, 0);
    r.flags = FileContentsFlags::SIZE;
    p.request(&r, t);
    p.response(&FileContentsResponse::new_size_response(1, 1 << 34), t);
    assert!(p.poll(t, "up").is_none());
    p.request(&read(2, 1 << 33), t);
    p.response(&chunk(2), t);
    assert!(
        p.poll(t, "up")
            .unwrap()
            .ends_with("running 4 17179869184 1")
    );
}
#[test]
fn cancellation_scoped_to_id_and_new_offer_resets_it() {
    let mut p = sample();
    let mut other = sample();
    let t = Instant::now();
    for task in [&mut p, &mut other] {
        task.request(&read(1, 0), t);
    }
    let id = p.batch.id;
    assert!(other.cancel(id).is_none());
    assert_eq!(p.cancel(id).unwrap(), [1]);
    assert!(!p.request(&read(2, 4), t));
    p.response(&chunk(1), t);
    assert_eq!(
        p.poll(t, "up").unwrap(),
        format!("{id} up cancelled 0 12 1")
    );
    p.offer(&[FileDescriptor::new("new").with_file_size(4)]);
    assert!(p.request(&read(3, 0), t));
    assert!(p.cancel(id).is_none());
    p.response(&chunk(3), t);
    assert!(p.poll(t, "up").unwrap().contains("finished 4 4 1"));
    assert!(other.poll(t, "down").unwrap().contains("running"));
}
