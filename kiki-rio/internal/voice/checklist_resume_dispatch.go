package voice

// A single pilot resume request rechecks the current Core item before Rio
// speaks. The internal read never advances the checklist.
func (s *voiceService) startChecklistResume(g *generation, local *dcsToolCall) bool {
	if g == nil || g.dcs == nil || g.checklistResumeCall != nil {
		return false
	}
	read := &dcsToolCall{Name: "query_checklist_status", CallID: local.CallID, ItemID: local.ItemID, Arguments: "{}"}
	if g.activityBound {
		if g.dcs.catalog == nil {
			return false
		}
		for name, tool := range g.dcs.catalog.byName {
			if tool.device == nil && tool.descriptor["id"] == "query_checklist_status" && tool.descriptor["readOnly"] == true {
				read.Name, read.publicationTool = name, tool
				break
			}
		}
		if read.publicationTool == nil {
			return false
		}
	} else if !g.dcs.bindCoreDescriptor(read) || read.coreDescriptor == nil || !read.readOnly() {
		return false
	}
	g.checklistResumeCall, g.checklistStatusCall = local, read
	s.dispatchDCSTool(g, read)
	return true
}
