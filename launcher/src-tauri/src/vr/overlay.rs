use openvr::ApplicationType;

pub struct SteamVrOverlay {
    context: Option<openvr::Context>,
    overlay_handle: Option<openvr::overlay::Handle>,
}

impl SteamVrOverlay {
    pub fn new() -> Self {
        Self {
            context: None,
            overlay_handle: None,
        }
    }

    pub fn init(&mut self) -> Result<(), String> {
        if self.context.is_some() {
            return Ok(());
        }

        let context = unsafe {
            openvr::init(ApplicationType::Overlay)
                .map_err(|e| format!("Failed to initialize OpenVR: {:?}", e))?
        };

        self.context = Some(context);
        Ok(())
    }

    pub fn create_dashboard_overlay(&mut self, key: &str, name: &str) -> Result<(), String> {
        if self.overlay_handle.is_some() {
            return Ok(());
        }
        let context = self.context.as_ref().ok_or("OpenVR not initialized")?;
        let overlay = context
            .overlay()
            .map_err(|e| format!("Failed to get overlay interface: {:?}", e))?;

        let handle = overlay
            .create_dashboard_overlay(key, name)
            .map_err(|e| format!("Failed to create dashboard overlay: {:?}", e))?;

        self.overlay_handle = Some(handle);
        Ok(())
    }

    pub fn show_overlay(&self) -> Result<(), String> {
        let context = self.context.as_ref().ok_or("OpenVR not initialized")?;
        let handle = self.overlay_handle.ok_or("Overlay handle not created")?;
        let overlay = context
            .overlay()
            .map_err(|e| format!("Failed to get overlay interface: {:?}", e))?;

        overlay
            .show_overlay(handle)
            .map_err(|e| format!("Failed to show overlay: {:?}", e))?;

        Ok(())
    }

    pub fn hide_overlay(&self) -> Result<(), String> {
        let context = self.context.as_ref().ok_or("OpenVR not initialized")?;
        let handle = self.overlay_handle.ok_or("Overlay handle not created")?;
        let overlay = context
            .overlay()
            .map_err(|e| format!("Failed to get overlay interface: {:?}", e))?;

        overlay
            .hide_overlay(handle)
            .map_err(|e| format!("Failed to hide overlay: {:?}", e))?;

        Ok(())
    }

    pub fn shutdown(&mut self) {
        self.overlay_handle = None;
        self.context = None;
    }
}
