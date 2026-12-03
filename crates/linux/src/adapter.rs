use agent_desktop_core::{
    AccessibilityNode, AdapterError, AppInventory, ClipboardContent, ClipboardFormat, Deadline,
    DragParams, EffectWitness, ElementState, HitTestResult, InputOps, InteractionLease, KeyCombo,
    LiveElement, MouseEvent, NativeHandle, ObservationOps, ObservationRequest, ObservationRoot,
    ObservedTree, OperationReport, Point, ProcessIdentity, Rect, RefEntry, SnapshotSurface,
    SurfaceInfo, TreeOptions, WindowFilter, WindowInfo,
};

use crate::system::SharedBus;

pub struct LinuxAdapter {
    bus: SharedBus,
}

impl LinuxAdapter {
    pub fn new() -> Self {
        Self {
            bus: SharedBus::default(),
        }
    }

    pub(crate) fn bus(&self) -> &SharedBus {
        &self.bus
    }
}

impl Drop for LinuxAdapter {
    /// The accessibility connection closes when the adapter drops, so the
    /// settle for the last X11 key is paid first, while the client is still on
    /// the bus. An adapter that leaves while another adapter still holds an
    /// announced connection removes no listener, so it waits for nothing and
    /// leaves that settle to the last one.
    fn drop(&mut self) {
        self.bus.release_announcement();
    }
}

impl Default for LinuxAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl ObservationOps for LinuxAdapter {
    fn is_nonspatial_target(&self, handle: &NativeHandle) -> bool {
        crate::system::tray::target_of(handle).is_some()
    }

    fn observe_tree(
        &self,
        root: ObservationRoot<'_>,
        request: &ObservationRequest,
    ) -> Result<ObservedTree, AdapterError> {
        if let ObservationRoot::Element { handle, .. } = &root
            && let Some(target) = crate::system::tray::target_of(handle)
        {
            return crate::system::tray::observe::observe(target, root, request.deadline);
        }
        crate::tree::observe_tree(self.bus(), root, request)
    }

    fn resolve_element_strict(
        &self,
        entry: &RefEntry,
        deadline: Deadline,
    ) -> Result<NativeHandle, AdapterError> {
        crate::tree::resolve_element_strict(self.bus(), entry, deadline)
    }

    fn validate_saved_ref_context(
        &self,
        entry: &RefEntry,
        observed_token: Option<&str>,
    ) -> Result<(), AdapterError> {
        crate::tree::menu::menu_resolve::validate_observed_context(entry, observed_token)
    }

    fn resolve_locator_anchor(
        &self,
        entry: &RefEntry,
        base: Option<&NativeHandle>,
        deadline: Deadline,
    ) -> Result<NativeHandle, AdapterError> {
        crate::tree::resolve_locator_anchor(self.bus(), entry, base, deadline)
    }

    fn resolve_shell_surface(
        &self,
        surface: SnapshotSurface,
        deadline: Deadline,
    ) -> Result<WindowInfo, AdapterError> {
        crate::system::shell::resolve_surface(self.bus(), surface, deadline)
    }

    fn get_live_value(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<Option<String>, AdapterError> {
        crate::tree::get_live_value(self.bus(), handle, deadline)
    }

    fn read_effect_witness(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<EffectWitness, AdapterError> {
        crate::tree::read_effect_witness(self.bus(), handle, deadline)
    }

    fn get_live_state(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<Option<ElementState>, AdapterError> {
        if let Some(target) = crate::system::tray::target_of(handle) {
            return crate::system::tray::live_state(target, deadline);
        }
        crate::tree::get_live_state(self.bus(), handle, deadline)
    }

    fn get_live_actions(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<Option<Vec<String>>, AdapterError> {
        if let Some(target) = crate::system::tray::target_of(handle) {
            return crate::system::tray::live_actions(target, deadline);
        }
        crate::tree::get_live_actions(self.bus(), handle, deadline)
    }

    fn get_live_element(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<LiveElement, AdapterError> {
        if let Some(target) = crate::system::tray::target_of(handle) {
            return crate::system::tray::live_element(target, deadline);
        }
        crate::tree::get_live_element(self.bus(), handle, deadline)
    }

    fn get_element_bounds(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<Option<Rect>, AdapterError> {
        if let Some(target) = crate::system::tray::target_of(handle) {
            return crate::system::tray::bounds(target, deadline);
        }
        crate::tree::get_element_bounds(self.bus(), handle, deadline)
    }

    fn observe_pointer(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<agent_desktop_core::PointerObservation, AdapterError> {
        if crate::system::tray::target_of(handle).is_some() {
            let bounds = self.get_element_bounds(handle, deadline)?;
            let states = self
                .get_live_state(handle, deadline)?
                .map_or_else(Vec::new, |state| state.states);
            return Ok(agent_desktop_core::PointerObservation { bounds, states });
        }
        let mut seen = crate::tree::live_read::observe_pointer(self.bus(), handle, deadline)?;
        if crate::input::wlroots::active() {
            // AT-SPI bounds are window-relative here; hover and drag aim in layout space.
            let (ox, oy) = crate::system::wlroots_support::prepare_activated().map_err(|m| {
                AdapterError::new(agent_desktop_core::ErrorCode::ActionFailed, m)
                    .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered())
            })?;
            seen = crate::tree::live_read::observe_pointer(self.bus(), handle, deadline)?;
            if let Some(b) = seen.bounds.as_mut() {
                b.x += ox;
                b.y += oy;
            }
        }
        Ok(seen)
    }

    fn pointer_position_refusal(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Option<AdapterError> {
        if crate::system::tray::target_of(handle).is_some() {
            return None;
        }
        crate::tree::live_read::pointer_refusal::pointer_position_refusal(
            self.bus(),
            handle,
            deadline,
        )
    }

    fn get_text_selection(
        &self,
        handle: &NativeHandle,
        deadline: Deadline,
    ) -> Result<Option<std::ops::Range<usize>>, AdapterError> {
        crate::tree::capabilities::text_selection::read_selection(self.bus(), handle, deadline)
    }

    fn hit_test(
        &self,
        handle: &NativeHandle,
        point: Point,
        deadline: Deadline,
    ) -> Result<HitTestResult, AdapterError> {
        if let Some(target) = crate::system::tray::target_of(handle) {
            return crate::system::tray::hit_test(target, point, deadline);
        }
        crate::tree::hit_test(self.bus(), handle, point, deadline)
    }

    fn confirm_pointer_receiver(
        &self,
        handle: &NativeHandle,
        point: Point,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        crate::input::physical::target_pointer::confirm_receiver(
            self.bus(),
            handle,
            &point,
            deadline,
        )
    }

    fn list_windows(
        &self,
        filter: &WindowFilter,
        deadline: Deadline,
    ) -> Result<Vec<WindowInfo>, AdapterError> {
        if !crate::input::wlroots::active() {
            return crate::system::list_windows(self.bus(), filter, deadline);
        }
        let base = crate::system::list_windows(self.bus(), filter, deadline);
        match base {
            Ok(mut windows) => {
                crate::system::wlroots_support::note_peers(&windows);
                let extra = crate::system::wlroots_support::extra_windows(&windows, filter);
                windows.extend(extra);
                Ok(windows)
            }
            Err(error) => {
                // The filter named nothing the accessibility tree knows. Offer
                // only compositor windows that have no accessibility window.
                let everything = agent_desktop_core::WindowFilter { focused_only: false, app: None };
                let known = crate::system::list_windows(self.bus(), &everything, deadline).unwrap_or_default();
                // `--app gnome-terminal` names the app loosely: retry with the
                // accessibility name that contains it (`gnome-terminal-server`).
                let loose = filter.app.as_deref().map(|q| q.to_lowercase());
                if let Some(real) = known
                    .iter()
                    .map(|w| w.app.clone())
                    .find(|a| loose.as_deref().is_some_and(|q| !q.is_empty() && a.to_lowercase().contains(q)))
                {
                    let retry = agent_desktop_core::WindowFilter { focused_only: filter.focused_only, app: Some(real) };
                    if let Ok(windows) = crate::system::list_windows(self.bus(), &retry, deadline) {
                        return Ok(windows);
                    }
                }
                let extra = crate::system::wlroots_support::extra_windows(&known, filter);
                if extra.is_empty() { Err(error) } else { Ok(extra) }
            }
        }
    }

    fn query_app_inventory(
        &self,
        query: agent_desktop_core::AppInventoryQuery<'_>,
        deadline: Deadline,
    ) -> Result<AppInventory, AdapterError> {
        crate::system::context::inventory::query(self.bus(), query, deadline)
    }

    fn list_surfaces(
        &self,
        process: ProcessIdentity,
        deadline: Deadline,
    ) -> Result<Vec<SurfaceInfo>, AdapterError> {
        crate::system::list_surfaces(self.bus(), &process, deadline)
    }

    fn get_tree(
        &self,
        window: &WindowInfo,
        options: &TreeOptions,
        deadline: Deadline,
    ) -> Result<AccessibilityNode, AdapterError> {
        self.observe_tree(
            ObservationRoot::Window(window),
            &ObservationRequest::snapshot(options, deadline),
        )?
        .into_accessibility_tree()
    }
}

impl InputOps for LinuxAdapter {
    fn physical_pointer_refusal(&self) -> Option<AdapterError> {
        match crate::input::backend::backend() {
            Ok(crate::input::backend::Backend::Wayland) if !crate::input::wlroots::active() => Some(
                crate::input::wayland::keysym_send::pointer_refusal("physical pointer input"),
            ),
            _ => None,
        }
    }

    fn keyboard_needs_window_activation(&self) -> bool {
        !matches!(
            crate::input::backend::backend(),
            Ok(crate::input::backend::Backend::Wayland)
        )
    }

    fn mouse_event(
        &self,
        event: MouseEvent,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        crate::input::deliver::mouse_event(&event, lease)
    }

    fn drag(
        &self,
        params: DragParams,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        crate::input::deliver::drag(&params, lease)
    }

    fn key_event(&self, _: &KeyCombo, _: bool, _: &InteractionLease) -> Result<(), AdapterError> {
        Err(crate::input::standalone::reject_standalone(
            "key-down/key-up",
        ))
    }

    fn get_clipboard_content(
        &self,
        format: ClipboardFormat,
        deadline: Deadline,
    ) -> Result<Option<ClipboardContent>, AdapterError> {
        crate::input::clipboard::set_clear::get_clipboard(format, deadline)
    }

    fn set_clipboard_content(
        &self,
        content: &ClipboardContent,
        lease: &InteractionLease,
    ) -> Result<OperationReport, AdapterError> {
        crate::input::clipboard::set_clear::set_clipboard(content, lease)?;
        Ok(OperationReport::clipboard_written("clipboard-set", false))
    }

    fn clear_clipboard(&self, lease: &InteractionLease) -> Result<OperationReport, AdapterError> {
        crate::input::clipboard::set_clear::clear_clipboard(lease)?;
        Ok(OperationReport::clipboard_written("clipboard-clear", false))
    }
}

#[cfg(test)]
#[path = "adapter_tests.rs"]
mod tests;
