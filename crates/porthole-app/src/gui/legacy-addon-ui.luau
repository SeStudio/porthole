-- Published addons used these names before settings supported status lines.
local ui = ...
ui.voice_speaker = ui.highlight_member
ui.voice_meter_error = function(message)
    ui.set_settings_status("meter-error", message)
end
ui.voice_meter = function(input, gain)
    local level = if input and gain then string.format("%d dBFS (%+d dB)", input, gain) else nil
    ui.set_settings_status("meter", level)
end
