use super::*;
use crate::ui::render_tests::Screen;
use local_charts_pine::outputs::{FontFamily, Size, TableCell, TablePosition, TextAlign};

fn table() -> TableOutput {
    let mut cells = Vec::new();
    for (row, values) in [
        ["Interval", "Trend", "Distance"],
        ["Daily", "Above", "+1.24%"],
        ["Weekly", "Above", "+3.75%"],
        ["Monthly", "Below", "−2.14%"],
    ]
    .iter()
    .enumerate()
    {
        for (column, text) in values.iter().enumerate() {
            cells.push(TableCell {
                column,
                row,
                text: (*text).into(),
                text_color: if row == 0 || column == 0 {
                    0xdadce1ff
                } else if row == 3 {
                    0xef5350ff
                } else {
                    0x54c780ff
                },
                background_color: (row == 0).then_some(0x303339ff),
                text_size: Size::Normal,
                text_font_family: FontFamily::Default,
                column_span: 1,
                row_span: 1,
                text_horizontal_align: TextAlign::Center,
                text_vertical_align: TextAlign::Center,
                width: 0.,
                height: 0.,
                tooltip: None,
            });
        }
    }
    TableOutput {
        id: 1,
        position: TablePosition::TopRight,
        columns: 3,
        rows: 4,
        background_color: Some(0x17191dff),
        border_color: Some(0x393c42ff),
        border_width: 1,
        frame_color: None,
        frame_width: 0,
        cells,
        force_overlay: false,
    }
}

#[test]
fn copying_preserves_grid_shape_and_quotes_text_without_repeating_merged_cells() {
    let mut table = table();
    table.cells[0].text = "Metric\t\"A\"\nB".into();
    table.cells[0].column_span = 2;
    table.cells.remove(1);
    table.cells.reverse();
    let text = tsv(&table).unwrap();
    assert!(text.starts_with("\"Metric\t\"\"A\"\"\nB\"\t\tDistance\nDaily\tAbove\t+1.24%"));
    assert!(text.ends_with("Monthly\tBelow\t−2.14%"));
    table.rows = usize::MAX;
    assert!(tsv(&table).is_none());
    table.rows = 4;
    table.cells[0].text = "a".repeat(COPY_LIMIT);
    assert!(tsv(&table).is_none());
}

#[test]
fn bottom_panel_selects_by_chart_and_instance_and_handles_missing_tables() {
    let data = [table()];
    let entries = [
        Entry {
            key: (1, 3),
            name: "First".into(),
            tables: Err("No inputs"),
        },
        Entry {
            key: (2, 3),
            name: "Second".into(),
            tables: Ok(&data),
        },
    ];
    for (name, width) in [("compact", 330.), ("regular", 820.)] {
        let mut screen = Screen::new(vec2(width, 460.));
        let render = |screen: &mut Screen| {
            screen.run(Vec::new(), |ui| {
                assert_eq!(show(ui, 8, &entries), None);
            })
        };
        for _ in 0..3 {
            render(&mut screen);
        }
        let first = render(&mut screen);
        assert!(Screen::words(&first).iter().any(|text| text == "No inputs"));
        select(&screen.ctx, 8, (2, 3));
        let second = render(&mut screen);
        assert!(Screen::words(&second).iter().any(|text| text == "Daily"));
        assert!(
            !Screen::words(&second)
                .iter()
                .any(|text| text == "No inputs")
        );
        screen.save(&format!("script-table-{name}"), second);
    }
}
