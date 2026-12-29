use crate::resource_browser::tabular_data::{TableDataSource, project_header};
use crate::resource_browser::vm_layout::TABLE_HIGHLIGHT_PREFIX_WIDTH;
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, HighlightSpacing, Padding, Row, Scrollbar, ScrollbarOrientation, ScrollbarState,
    StatefulWidget, Table, TableState,
};
use vim_rs::types::enums::MoTypesEnum;
use vim_rs::types::structs::ManagedObjectReference;

/// A widget that displays a list of virtual machines.
pub struct ResourceTableWidget<'a> {
    resources: &'a mut dyn TableDataSource,
    parent: &'a Option<(ManagedObjectReference, String)>,
}

impl<'a> ResourceTableWidget<'a> {
    pub(crate) fn new(
        resources: &'a mut dyn TableDataSource,
        parent: &'a Option<(ManagedObjectReference, String)>,
    ) -> Self {
        Self { resources, parent }
    }
}

impl<'a> StatefulWidget for ResourceTableWidget<'a> {
    type State = TableState;
    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        let filter = self.resources.get_filter();
        let hint_style: Style = Style::default().fg(Color::LightCyan);

        let hint = if filter.is_some() {
            vec![Span::styled("Esc - clear filter", hint_style)]
        } else {
            vec![Span::default()]
        };

        let mut title_items = Vec::new();
        title_items.push(Span::styled(
            self.resources.get_title(),
            Style::default().fg(Color::White),
        ));
        title_items.push(Span::from(" ("));
        title_items.push(if let Some(filter) = &filter {
            Span::styled(
                format!("filter: {}", filter),
                Style::default().fg(Color::Magenta),
            )
        } else {
            Span::styled("all", Style::default().fg(Color::Magenta))
        });
        title_items.push(Span::from(")["));

        let len = self.resources.len();
        let total = self.resources.total_count();
        let count = if len != total {
            format!("{} / {}", len, total)
        } else {
            format!("{}", len)
        };
        title_items.push(Span::styled(count, Style::default().fg(Color::White)));
        title_items.push(Span::from("]"));

        if let Some((id, name)) = self.parent {
            title_items.push(Span::from(" - "));
            title_items.push(Span::styled(
                object_handle(id, name),
                Style::default().fg(Color::Green),
            ));
        }

        let title = Line::from(title_items).alignment(ratatui::layout::Alignment::Center);

        let block = Block::bordered()
            .title(title)
            .title_bottom(
                Line::from(vec![
                    Span::raw(" "),
                    Span::styled("vTUI version: ", Style::default().fg(Color::DarkGray)),
                    Span::styled(
                        env!("CARGO_PKG_VERSION"),
                        Style::default().fg(Color::DarkGray),
                    ),
                    Span::raw(" "),
                ])
                .alignment(Alignment::Left),
            )
            .title_bottom(
                Line::styled("↑↓ - scroll", hint_style)
                    .alignment(ratatui::layout::Alignment::Right),
            )
            .title_bottom(hint)
            .border_style(Style::default().fg(Color::Gray))
            .padding(Padding::right(1));

        let inner = block.inner(area);

        let sort_setting = self.resources.get_sort_setting();
        let header_row = self.resources.header_row();
        let columns_budget = inner.width.saturating_sub(TABLE_HIGHLIGHT_PREFIX_WIDTH);
        let layout = self.resources.column_layout(columns_budget);
        let header = Row::new(project_header(
            &header_row,
            &layout.visible_indices,
            sort_setting,
        ))
        .style(Style::default().fg(Color::Cyan));

        if state.selected().is_none() && !self.resources.is_empty() {
            state.select(Some(0));
        }

        let mut sb_state = ScrollbarState::new(self.resources.len())
            .position(state.selected().unwrap_or(0))
            .viewport_content_length(inner.height.saturating_sub(1) as usize);

        // Build only the rows on the screen. Every row is one line high.
        let len = self.resources.len();
        let height = inner.height.saturating_sub(1).max(1) as usize;
        let selected = state.selected().map(|s| s.min(len.saturating_sub(1)));
        let mut offset = state.offset().min(len.saturating_sub(1));
        if let Some(selected) = selected {
            offset = offset.clamp((selected + 1).saturating_sub(height), selected);
        }
        *state = TableState::new()
            .with_offset(offset)
            .with_selected(selected);
        let rows = self.resources.visible_rows(&layout, offset, height);
        let mut on_screen = TableState::new().with_selected(selected.map(|s| s - offset));

        let table = Table::new(rows, layout.constraints.clone())
            .block(block)
            .header(header)
            .highlight_spacing(HighlightSpacing::Always)
            .highlight_symbol("▶ ")
            .row_highlight_style(Style::default().bg(Color::DarkGray));

        StatefulWidget::render(table, area, buf, &mut on_screen);

        let sb = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_style(Style::default().bg(Color::DarkGray).fg(Color::DarkGray))
            .thumb_style(Style::default().bg(Color::Gray).fg(Color::Gray));

        let sb_area = Rect {
            x: inner.x + inner.width,
            y: inner.y,
            width: 1,
            height: inner.height,
        };
        StatefulWidget::render(sb, sb_area, buf, &mut sb_state);
    }
}

/// Devises a simple string representation of an object form its type and name.
fn object_handle(id: &ManagedObjectReference, name: &String) -> String {
    let type_str = match id.r#type {
        MoTypesEnum::VirtualMachine => "VM",
        MoTypesEnum::HostSystem => "Host",
        MoTypesEnum::Datastore => "Datastore",
        MoTypesEnum::ClusterComputeResource => "Cluster",
        MoTypesEnum::Network => "Network",
        MoTypesEnum::DistributedVirtualPortgroup => "DVPG",
        MoTypesEnum::OpaqueNetwork => "NSX",
        _ => "Unknown",
    };
    format!("{}: {}", type_str, name)
}

#[cfg(test)]
mod snapshot_tests {
    use super::ResourceTableWidget;
    use crate::resource_browser::tabular_data::TableDataSource;
    use crate::resource_type::ResourceType;
    use insta::assert_snapshot;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Constraint;
    use ratatui::widgets::{Cell, Row, TableState};
    use vim_rs::types::enums::MoTypesEnum;
    use vim_rs::types::structs::ManagedObjectReference;

    /// Minimal [`TableDataSource`] for widget snapshots (no vim_rs server).
    struct MockTableSource {
        title: &'static str,
        header: Vec<&'static str>,
        widths: Vec<Constraint>,
        rows: Vec<Row<'static>>,
        filter: Option<String>,
        sort: Option<(usize, bool)>,
        resource_type: ResourceType,
    }

    impl MockTableSource {
        fn new(title: &'static str, rows: Vec<Row<'static>>) -> Self {
            Self {
                title,
                header: vec!["ID", "Name", "Note"],
                widths: vec![Constraint::Min(8), Constraint::Min(14), Constraint::Min(10)],
                rows,
                filter: None,
                sort: None,
                resource_type: ResourceType::VirtualMachine,
            }
        }
    }

    impl TableDataSource for MockTableSource {
        fn get_title(&self) -> &'static str {
            self.title
        }
        fn set_filter(&mut self, filter: Option<String>) {
            self.filter = filter;
        }
        fn get_filter(&self) -> Option<String> {
            self.filter.clone()
        }
        fn set_sort_column(&mut self, column: Option<usize>) {
            if let Some(c) = column {
                if c < self.header.len() {
                    self.sort = Some((c, false));
                }
            } else {
                self.sort = None;
            }
        }
        fn get_sort_setting(&self) -> Option<(usize, bool)> {
            self.sort
        }
        fn set_sort_setting(&mut self, column: usize, descending: bool) {
            self.sort = Some((column, descending));
        }
        fn iter<'a>(&'a mut self) -> Box<dyn Iterator<Item = Row<'static>> + 'a> {
            Box::new(self.rows.clone().into_iter())
        }
        fn is_empty(&mut self) -> bool {
            self.rows.is_empty()
        }
        fn len(&mut self) -> usize {
            self.rows.len()
        }
        fn total_count(&self) -> usize {
            self.rows.len()
        }
        fn column_sizes(&self) -> Vec<Constraint> {
            self.widths.clone()
        }
        fn header_row(&self) -> Vec<&'static str> {
            self.header.clone()
        }
        fn invalidate(&mut self) {}
        fn item_at_index(&mut self, index: usize) -> Option<(ManagedObjectReference, String)> {
            let id = ManagedObjectReference {
                r#type: MoTypesEnum::VirtualMachine,
                value: format!("vm-{index}"),
            };
            Some((id, format!("row-{index}")))
        }
        fn resource_type(&self) -> ResourceType {
            self.resource_type
        }
    }

    fn row_three_cells(a: &str, b: &str, c: &str) -> Row<'static> {
        Row::new(vec![
            Cell::from(a.to_string()),
            Cell::from(b.to_string()),
            Cell::from(c.to_string()),
        ])
    }

    fn draw_table(
        mock: &mut MockTableSource,
        parent: &Option<(ManagedObjectReference, String)>,
        table_state: &mut TableState,
        width: u16,
        height: u16,
    ) -> String {
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        term.draw(|f| {
            let w = ResourceTableWidget::new(mock, parent);
            f.render_stateful_widget(w, f.area(), table_state);
        })
        .unwrap();
        format!("{}", term.backend())
    }

    #[test]
    fn resource_table_empty_snapshot() {
        let mut mock = MockTableSource::new("Mock VMs", vec![]);
        let parent = None;
        let mut state = TableState::default();
        assert_snapshot!(draw_table(&mut mock, &parent, &mut state, 72, 14));
    }

    #[test]
    fn resource_table_two_rows_snapshot() {
        let mut mock = MockTableSource::new(
            "Mock VMs",
            vec![
                row_three_cells("vm-1", "alpha", "ok"),
                row_three_cells("vm-2", "beta", "ok"),
            ],
        );
        let parent = None;
        let mut state = TableState::default();
        assert_snapshot!(draw_table(&mut mock, &parent, &mut state, 72, 16));
    }

    #[test]
    fn resource_table_with_filter_and_parent_snapshot() {
        let mut mock =
            MockTableSource::new("Mock VMs", vec![row_three_cells("vm-9", "gamma", "ok")]);
        mock.set_filter(Some("gamma".into()));
        mock.set_sort_setting(1, false);
        let parent = Some((
            ManagedObjectReference {
                r#type: MoTypesEnum::ClusterComputeResource,
                value: "domain-c7".into(),
            },
            "lab-cluster".into(),
        ));
        let mut state = TableState::default();
        assert_snapshot!(draw_table(&mut mock, &parent, &mut state, 80, 16));
    }

    mod vm_responsive {
        use super::*;
        use crate::resource_browser::tabular_data::{ColumnLayout, project_cells, project_header};
        use crate::resource_browser::vm_layout::{TABLE_HIGHLIGHT_PREFIX_WIDTH, vm_column_layout};

        /// Eight-column VM fixture with responsive `column_layout`.
        struct VmResponsiveMockSource {
            rows: Vec<Vec<Cell<'static>>>,
            sort: Option<(usize, bool)>,
        }

        impl VmResponsiveMockSource {
            fn sample_row() -> Vec<Cell<'static>> {
                vec![
                    Cell::from("vm-1001"),
                    Cell::from("● "),
                    Cell::from("● "),
                    Cell::from("production-database-replica-east"),
                    Cell::from("Ubuntu Linux 64-bit"),
                    Cell::from("120.5 GB"),
                    Cell::from("▁▂▃  250MHz"),
                    Cell::from("▁▂▃  4.0G"),
                ]
            }

            fn new() -> Self {
                Self {
                    rows: vec![Self::sample_row()],
                    sort: None,
                }
            }
        }

        impl TableDataSource for VmResponsiveMockSource {
            fn get_title(&self) -> &'static str {
                "Virtual Machines"
            }
            fn set_filter(&mut self, _: Option<String>) {}
            fn get_filter(&self) -> Option<String> {
                None
            }
            fn set_sort_column(&mut self, _: Option<usize>) {}
            fn get_sort_setting(&self) -> Option<(usize, bool)> {
                self.sort
            }
            fn set_sort_setting(&mut self, column: usize, descending: bool) {
                self.sort = Some((column, descending));
            }
            fn iter<'a>(&'a mut self) -> Box<dyn Iterator<Item = Row<'static>> + 'a> {
                let layout = vm_column_layout(u16::MAX);
                self.iter_for_layout(&layout)
            }
            fn is_empty(&mut self) -> bool {
                self.rows.is_empty()
            }
            fn len(&mut self) -> usize {
                self.rows.len()
            }
            fn total_count(&self) -> usize {
                self.rows.len()
            }
            fn column_sizes(&self) -> Vec<Constraint> {
                vm_column_layout(u16::MAX).constraints
            }
            fn header_row(&self) -> Vec<&'static str> {
                vec![
                    "ID ",
                    "S ",
                    "P ",
                    "Name ",
                    "OS ",
                    "Used Space ",
                    "CPU ",
                    "Memory ",
                ]
            }
            fn invalidate(&mut self) {}
            fn item_at_index(&mut self, _: usize) -> Option<(ManagedObjectReference, String)> {
                None
            }
            fn resource_type(&self) -> ResourceType {
                ResourceType::VirtualMachine
            }
            fn column_layout(&self, columns_budget: u16) -> ColumnLayout {
                vm_column_layout(columns_budget)
            }
            fn iter_for_layout<'a>(
                &'a mut self,
                layout: &ColumnLayout,
            ) -> Box<dyn Iterator<Item = Row<'static>> + 'a> {
                let visible = layout.visible_indices.clone();
                Box::new(
                    self.rows
                        .iter()
                        .map(move |cells| Row::new(project_cells(cells, &visible))),
                )
            }
        }

        /// `columns_budget = inner.width - highlight`; inner.width ≈ outer - 3 (borders + right pad).
        fn outer_width_for_columns_budget(columns_budget: u16) -> u16 {
            columns_budget + TABLE_HIGHLIGHT_PREFIX_WIDTH + 3
        }

        fn draw_vm_table(mock: &mut VmResponsiveMockSource, outer_width: u16) -> String {
            let parent = None;
            let mut state = TableState::default();
            let mut term = Terminal::new(TestBackend::new(outer_width, 14)).unwrap();
            term.draw(|f| {
                let w = ResourceTableWidget::new(mock, &parent);
                f.render_stateful_widget(w, f.area(), &mut state);
            })
            .unwrap();
            format!("{}", term.backend())
        }

        #[test]
        fn sort_arrow_on_visible_os_not_on_name_only_layout() {
            let header = [
                "ID ",
                "S ",
                "P ",
                "Name ",
                "OS ",
                "Used Space ",
                "CPU ",
                "Memory ",
            ];
            let name_only = vm_column_layout(25).visible_indices;
            let with_os = vm_column_layout(55).visible_indices;
            let hidden = project_header(&header, &name_only, Some((4, false)));
            let visible = project_header(&header, &with_os, Some((4, false)));
            let hidden_text = format!("{hidden:?}");
            let visible_text = format!("{visible:?}");
            assert!(!hidden_text.contains('▲'));
            assert!(visible_text.contains('▲'));
        }

        #[test]
        fn vm_table_name_only_snapshot() {
            let mut mock = VmResponsiveMockSource::new();
            assert_snapshot!(draw_vm_table(&mut mock, outer_width_for_columns_budget(25)));
        }

        #[test]
        fn vm_table_tier_status_power_snapshot() {
            let mut mock = VmResponsiveMockSource::new();
            assert_snapshot!(draw_vm_table(&mut mock, outer_width_for_columns_budget(30)));
        }

        #[test]
        fn vm_table_tier_with_id_snapshot() {
            let mut mock = VmResponsiveMockSource::new();
            assert_snapshot!(draw_vm_table(&mut mock, outer_width_for_columns_budget(39)));
        }

        #[test]
        fn vm_table_tier_with_os_snapshot() {
            let mut mock = VmResponsiveMockSource::new();
            assert_snapshot!(draw_vm_table(&mut mock, outer_width_for_columns_budget(55)));
        }

        #[test]
        fn vm_table_tier_with_used_space_snapshot() {
            let mut mock = VmResponsiveMockSource::new();
            assert_snapshot!(draw_vm_table(&mut mock, outer_width_for_columns_budget(68)));
        }

        #[test]
        fn vm_table_full_width_snapshot() {
            let mut mock = VmResponsiveMockSource::new();
            assert_snapshot!(draw_vm_table(
                &mut mock,
                outer_width_for_columns_budget(120)
            ));
        }
    }
}
