use super::*;

#[derive(Default)]
pub(in crate::ui::trade::ticket) struct Form {
    advanced: bool,
    saved: Option<(Draft, Arc<Request>)>,
    preset_issue: Option<Issue>,
    pub(in crate::ui::trade::ticket) focus: Option<Role>,
}

impl Form {
    pub(in crate::ui::trade::ticket) fn projection(
        &mut self,
        s: &Snapshot,
        d: &Draft,
    ) -> Result<Arc<Request>, Issue> {
        if let Some((saved, r)) = &self.saved
            && saved == d
            && r.current(s).is_ok()
        {
            return Ok(r.clone());
        }
        self.saved = None;
        let next = Arc::new(d.request(s, false)?);
        self.saved = Some((d.clone(), next.clone()));
        Ok(next)
    }

    pub(super) fn advanced(
        &mut self,
        ui: &mut Ui,
        s: &Snapshot,
        d: &mut Draft,
        actions: &mut Vec<Action>,
    ) {
        let routes = &s.market.routes;
        let current = routes.get(d.route);
        let label = current.map_or(issue(Issue::Route), |r| &*r.name);
        if kit::disclosure::row(
            ui,
            ui.scope_id().with("advanced"),
            self.advanced,
            tr!("Advanced"),
            label,
            &[],
            true,
        )
        .clicked()
        {
            self.advanced = !self.advanced;
        }
        if !self.advanced && current.is_some() {
            return;
        }
        ui.horizontal(|ui| {
            caption(ui, tr!("Route"));
            let names = routes.iter().map(|v| v.name.as_ref()).collect::<Vec<_>>();
            if let Some(i) = picker(
                ui,
                ui.available_width(),
                &names,
                d.route,
                !routes.is_empty(),
                tr!("Route"),
            ) {
                d.route = i;
            }
        });
        if d.existing {
            return;
        }
        ui.horizontal(|ui| {
            let names = s
                .presets
                .iter()
                .map(|v| v.name.as_ref())
                .collect::<Vec<_>>();
            if let Some(i) = picker(
                ui,
                ui.available_width() * 0.58,
                &names,
                names.len(),
                !names.is_empty(),
                tr!("Preset"),
            ) {
                self.preset_issue = s.presets[i].apply(d, s).err();
            }
            let preset = self.projection(s, d).ok().and_then(|r| Preset::capture(&r));
            if button(
                ui,
                tr!("Save preset"),
                ui.available_width(),
                None,
                preset.is_some(),
            )
            .clicked()
                && let Some(preset) = preset
            {
                actions.push(Action::SavePreset(preset));
            }
        });
        if let Some(why) = self.preset_issue {
            line(ui, issue(why), kit::ORANGE);
        }
        ui.separator();
    }
}
