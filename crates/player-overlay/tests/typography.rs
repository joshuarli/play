use player_overlay::{Align, Color, Outline, TextBlock, TextEngine, TextLayout, TextStyle, Weight};

fn layout(text: &str, max_width: Option<f64>) -> std::sync::Arc<TextLayout> {
    aligned(text, max_width, Align::Center)
}

fn aligned(text: &str, max_width: Option<f64>, align: Align) -> std::sync::Arc<TextLayout> {
    let mut engine = TextEngine::new().expect("text engine starts");
    let block = TextBlock {
        text: text.to_owned(),
        style: TextStyle { size: 32.0, weight: Weight::Regular, color: Color::WHITE, outline: None },
        max_width,
        align,
    };
    engine.layout(&block).expect("text lays out")
}

fn inked(layout: &TextLayout) -> usize {
    layout.canvas.rgba.as_chunks::<4>().0.iter().filter(|pixel| pixel[3] > 128).count()
}

fn assert_renders(text: &str) -> std::sync::Arc<TextLayout> {
    let layout = layout(text, None);
    assert_eq!(layout.missing_glyphs, 0, "{text}: {:?}", layout.lines);
    assert!(inked(&layout) > 50, "{text} paints glyphs");
    assert_eq!(layout.lines.len(), 1);
    assert_eq!(layout.lines[0].range, 0..text.len());
    layout
}

fn directions(layout: &TextLayout) -> Vec<bool> {
    layout.lines.iter().flat_map(|line| line.runs.iter().map(|run| run.right_to_left)).collect()
}

#[test]
fn scripts_shape_with_installed_fonts() {
    for text in [
        "The quick brown fox",
        "Привет, мир",
        "Γειά σου κόσμε",
        "你好，世界",
        "こんにちは世界",
        "안녕하세요",
        "สวัสดีชาวโลก",
        "नमस्ते दुनिया",
    ] {
        assert_renders(text);
    }
}

#[test]
fn arabic_and_hebrew_run_right_to_left() {
    for text in ["مرحبا بالعالم", "שלום עולם"] {
        let layout = assert_renders(text);
        assert!(directions(&layout).iter().all(|rtl| *rtl), "{text}");
    }
}

#[test]
fn arabic_letters_join_into_contextual_forms() {
    let joined = layout("ببب", None);
    let isolated = layout("ب ب ب", None);
    let glyphs = |layout: &TextLayout| -> Vec<u32> {
        layout.lines[0].runs.iter().flat_map(|run| run.glyphs.clone()).collect()
    };
    let joined = glyphs(&joined);
    let isolated = glyphs(&isolated);
    assert!(joined.iter().any(|glyph| !isolated.contains(glyph)), "joined {joined:?} isolated {isolated:?}");
}

#[test]
fn mixed_direction_text_keeps_both_runs() {
    let layout = assert_renders("Hello שלום world");
    let directions = directions(&layout);
    assert!(directions.contains(&true) && directions.contains(&false), "{directions:?}");
}

#[test]
fn devanagari_conjuncts_form_fewer_glyphs_than_characters() {
    let text = "क्षत्रिय";
    let layout = assert_renders(text);
    let glyphs: usize = layout.lines[0].runs.iter().map(|run| run.glyphs.len()).sum();
    assert!(glyphs < text.chars().count(), "{glyphs} glyphs");
}

#[test]
fn combining_marks_attach_without_widening() {
    let base = layout("e", None);
    let marked = layout("e\u{301}\u{323}", None);
    assert_eq!(marked.missing_glyphs, 0);
    assert!((marked.text_width - base.text_width).abs() < 1.0);
}

#[test]
fn emoji_render_in_color() {
    let layout = assert_renders("🎬🍿");
    let colored = layout
        .canvas
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[3] > 200 && (pixel[0] != pixel[1] || pixel[1] != pixel[2]))
        .count();
    assert!(colored > 50, "emoji keep their own colors");
}

#[test]
fn long_text_wraps_within_the_width() {
    let text = "The quick brown fox jumps over the lazy dog and keeps on running";
    let layout = layout(text, Some(300.0));
    assert!(layout.lines.len() >= 3, "{:?}", layout.lines);
    for line in &layout.lines {
        assert!(line.width <= 300.0, "{line:?}");
    }
    let rejoined: Vec<&str> = layout.lines.iter().map(|line| text[line.range.clone()].trim()).collect();
    assert_eq!(rejoined.join(" "), text);
}

#[test]
fn hard_breaks_start_new_lines() {
    let layout = layout("first\nsecond", None);
    assert_eq!(layout.lines.len(), 2);
    assert_eq!(layout.lines[1].range, 6..12);
    assert!(layout.lines[1].baseline > layout.lines[0].baseline);
    assert!(layout.height() >= layout.text_height);
}

/// The left edge of each line's first run.
fn line_starts(layout: &TextLayout) -> Vec<f64> {
    layout.lines.iter().map(|line| line.runs[0].x[0]).collect()
}

#[test]
fn each_line_starts_where_its_paragraph_is_read_from() {
    let text = "a line that is long enough to be the widest\nabc שלום\nשלום abc";
    let [start, center, end] = [Align::Start, Align::Center, Align::End].map(|align| aligned(text, None, align));
    let room: Vec<f64> = start.lines.iter().map(|line| start.text_width - line.width).collect();
    assert!(room[1] > 50.0 && room[2] > 50.0, "{room:?}");
    let near = |a: Vec<f64>, b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2.0);
    assert!(near(line_starts(&start), [0.0, 0.0, room[2]]), "{:?} {room:?}", line_starts(&start));
    assert!(near(line_starts(&center), [0.0, room[1] / 2.0, room[2] / 2.0]), "{:?} {room:?}", line_starts(&center));
    assert!(near(line_starts(&end), [0.0, room[1], 0.0]), "{:?} {room:?}", line_starts(&end));
}

#[test]
fn wrapped_right_to_left_lines_all_end_at_the_right_edge() {
    let layout = aligned("שלום עולם שלום עולם שלום עולם שלום", Some(200.0), Align::Start);
    assert!(layout.lines.len() >= 2, "{:?}", layout.lines);
    for (line, start) in layout.lines.iter().zip(line_starts(&layout)) {
        assert!((start + line.width - layout.text_width).abs() < 2.0, "{line:?}");
    }
}

/// The rows of ink above and below the first baseline.
fn ink_reach(layout: &TextLayout) -> (f64, f64) {
    let width = layout.canvas.width as usize;
    let is_inked = |row: &[[u8; 4]]| row.iter().any(|pixel| pixel[3] > 32);
    let rows: Vec<bool> = layout.canvas.rgba.as_chunks::<4>().0.chunks(width).map(is_inked).collect();
    let baseline = layout.inset + layout.lines[0].baseline;
    let first = rows.iter().position(|inked| *inked).expect("the text paints");
    let last = rows.iter().rposition(|inked| *inked).expect("the text paints");
    (baseline - first as f64, last as f64 + 1.0 - baseline)
}

#[test]
fn a_tall_font_moves_only_its_own_line() {
    let steps = |text: &str| -> Vec<f64> {
        let layout = layout(text, None);
        let mut edges: Vec<f64> = layout.lines.iter().map(|line| line.baseline).collect();
        edges.push(layout.text_height);
        edges.windows(2).map(|pair| pair[1] - pair[0]).collect()
    };
    let plain = steps("one\ntwo\nthree\nfour\nfive");
    let mixed = steps("one\ntwo\nที่ปู่\nfour\nfive");
    // The line above ends where the tall one starts, and the line below starts where it ends.
    assert_eq!((mixed[0], mixed[3], mixed[4]), (plain[0], plain[3], plain[4]), "{mixed:?} {plain:?}");
    assert!(mixed[1] >= plain[1] && mixed[2] >= plain[2] - 1.0, "{mixed:?} {plain:?}");
}

#[test]
fn lines_with_stacked_marks_do_not_touch() {
    for text in ["ที่ปู่ผู้ใหญ่", "हिन्दी में कृपौं", "میں ٹھیک ہوں", "你好，世界", "안녕하세요"] {
        let mut engine = TextEngine::new().expect("text engine starts");
        let mut lay = |text: String| {
            let outline = Some(Outline { width: 1.65, color: Color::BLACK });
            let style = TextStyle { size: 32.0, weight: Weight::Regular, color: Color::WHITE, outline };
            engine.layout(&TextBlock { text, style, max_width: None, align: Align::Center }).expect("text lays out")
        };
        let (above, below) = ink_reach(&lay(text.to_owned()));
        let lines = lay(format!("{text}\n{text}\n{text}")).lines.clone();
        for pair in lines.windows(2) {
            let step = pair[1].baseline - pair[0].baseline;
            assert!(above + below <= step, "{text}: {above} above and {below} below in lines {step} apart");
        }
    }
}

#[test]
fn unassigned_code_points_count_as_missing() {
    let layout = layout("\u{10FFFD}", None);
    assert!(layout.missing_glyphs > 0);
}

fn colored_pixels(layout: &TextLayout) -> usize {
    layout
        .canvas
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[3] > 200 && (pixel[0] != pixel[1] || pixel[1] != pixel[2]))
        .count()
}

fn glyph_count(layout: &TextLayout) -> usize {
    layout.lines.iter().flat_map(|line| &line.runs).map(|run| run.glyphs.len()).sum()
}

fn font_names(layout: &TextLayout) -> Vec<String> {
    layout.lines.iter().flat_map(|line| line.runs.iter().map(|run| run.font.clone())).collect()
}

#[test]
fn zwj_emoji_sequence_stays_one_cluster_in_one_font() {
    let family = layout("👨\u{200D}👩\u{200D}👧", None);
    assert_eq!(family.missing_glyphs, 0, "{:?}", family.lines);
    assert_eq!(font_names(&family).len(), 1, "{:?}", font_names(&family));
    assert_eq!(glyph_count(&family), 1, "the sequence ligates into one glyph");
    assert!(inked(&family) > 50);
}

#[test]
fn keycap_sequence_is_not_split_across_fonts() {
    let keycap = layout("1\u{FE0F}\u{20E3}", None);
    assert_eq!(keycap.missing_glyphs, 0, "{:?}", keycap.lines);
    assert_eq!(font_names(&keycap).len(), 1, "{:?}", font_names(&keycap));
    assert_eq!(glyph_count(&keycap), 1, "the keycap sequence ligates into one glyph in {:?}", font_names(&keycap));
    assert!(colored_pixels(&keycap) > 50);
}

#[test]
fn skin_tone_modifier_joins_its_base() {
    let waving = layout("👋🏽", None);
    assert_eq!(waving.missing_glyphs, 0, "{:?}", waving.lines);
    assert_eq!(glyph_count(&waving), 1);
    assert_eq!(font_names(&waving).len(), 1);
}

#[test]
fn flag_pair_stays_one_cluster() {
    let flag = layout("🇯🇵", None);
    assert_eq!(flag.missing_glyphs, 0, "{:?}", flag.lines);
    assert_eq!(glyph_count(&flag), 1);
}

#[test]
fn combining_marks_on_a_fallback_base_stay_with_it() {
    let thai = layout("ก\u{0E49}\u{0E34}", None);
    assert_eq!(thai.missing_glyphs, 0, "{:?}", thai.lines);
    assert_eq!(font_names(&thai).len(), 1, "{:?}", font_names(&thai));

    let latin = layout("a\u{20DD}", None);
    assert_eq!(latin.missing_glyphs, 0, "{:?}", latin.lines);
    assert_eq!(font_names(&latin).len(), 1, "{:?}", font_names(&latin));
}
