local OS = porthole.os()
local NETMASK_BITS = "24"
local EXIT_SHARED = 6
local EXIT_SERVICE_SILENT = 5
local EXIT_SERVICE_STALE = 7
local EXIT_SERVICE_BUSY = 8
local t = porthole.t

local function setting(key, default)
	local v = porthole.config.get(key)
	if v == nil or v == "" then
		return default
	end
	return v
end

local me
local helper
local warned = false
local addrs = {}
local asked = false
local host_on = false
-- Each flip of the host's switch costs a member a notice or a password prompt, so after one a
-- member waits FLIP_HOLD ticks before it follows the host turning the LAN back on.
local FLIP_HOLD = 10
local flip_hold = 0
local on_due = false
local off_notice_due = false
-- A member re-greets the host a few times until it answers.
local heard = false
local greetings = 0
local greet_ticks = 0
local joined = false
local lan_up = false
-- After a reconnect the host's new adapter can lag, so a dead helper is retried.
local RETRIES = 3
local RETRY_TICKS = 6
local retries_left = RETRIES
local retry_in = 0
-- Set while the helper stops to start again with new settings; past RESTART_TICKS it starts
-- anyway (an elevation card that was never answered has no exit to wait for).
local restarting = false
local restart_wait = 0
local RESTART_TICKS = 20
-- Which start the running helper came from: a helper stopped earlier can exit after a new one started.
local generation = 0
local last_said
local render_tab
local host_publish
local refreshing = false

local lan_subnet
local shared_ip

local function host_subnet()
	local chosen = setting("subnet", "")
	if chosen ~= "" then
		return chosen
	end
	local acc = 0
	for c in tostring(porthole.steam_id()):gmatch("%d") do
		acc = (acc * 10 + (c:byte() - 48)) % 250
	end
	return "10.99." .. tostring(acc + 1)
end

-- What the host sends reaches the LAN helper: a private network and a host octet, nothing else.
local function private_net(net)
	local a, b, c = net:match("^(%d+)%.(%d+)%.(%d+)$")
	a, b, c = tonumber(a), tonumber(b), tonumber(c)
	if not (a and b and c) or b > 255 or c > 255 then
		return false
	end
	return a == 10 or (a == 172 and b >= 16 and b <= 31) or (a == 192 and b == 168) or (a == 100 and b >= 64 and b <= 127)
end

local function subnet()
	if porthole.role() == "host" then
		return host_subnet()
	end
	return lan_subnet or (setting("subnet", "") ~= "" and setting("subnet", "") or "10.99.0")
end

local function my_ip()
	local octet = me and addrs[me]
	return octet and (subnet() .. "." .. octet) or nil
end

-- ---- addresses ----

-- Digit by digit: a 17-digit Steam id is past what a double holds exactly.
local function preferred_octet(id)
	local acc = 0
	for c in id:gmatch("%d") do
		acc = (acc * 10 + (c:byte() - 48)) % 253
	end
	return acc + 2
end

local function assign(id)
	if addrs[id] then
		return false
	end
	local taken = {}
	for _, o in pairs(addrs) do
		taken[o] = true
	end
	local octet = preferred_octet(id)
	for _ = 1, 253 do
		if not taken[octet] then
			addrs[id] = octet
			return true
		end
		octet = octet + 1
		if octet > 254 then
			octet = 2
		end
	end
	return false
end

-- In pieces under the 4 KB message limit; a member adds each piece to what it has.
local function table_lines()
	local head = "addr net=" .. subnet() .. " "
	local lines, parts, size = {}, {}, #head
	for id, octet in pairs(addrs) do
		local part = id .. ":" .. octet
		if size + #part + 1 > 4000 and #parts > 0 then
			lines[#lines + 1] = head .. table.concat(parts, ",")
			parts, size = {}, #head
		end
		parts[#parts + 1] = part
		size = size + #part + 1
	end
	lines[#lines + 1] = head .. table.concat(parts, ",")
	return lines
end

-- Someone who left keeps their address for a quick return, until the table grows past this.
local KEEP_DEPARTED_UNTIL = 120

local function forget_departed(members)
	local count = 0
	for _ in pairs(addrs) do
		count = count + 1
	end
	if count <= KEEP_DEPARTED_UNTIL then
		return
	end
	local present = {}
	for _, m in ipairs(members) do
		present[m.steam_id] = true
	end
	for id in pairs(addrs) do
		if not present[id] then
			addrs[id] = nil
		end
	end
end

local function show_addresses()
	local on = lan_up
	for _, m in ipairs(porthole.roster()) do
		local octet = addrs[m.steam_id]
		porthole.ui.set_member_field({
			member = m.steam_id,
			key = "ip",
			label = t("field_ip"),
			icon = "network",
			value = on and octet and (subnet() .. "." .. octet) or nil,
		})
	end
	render_tab()
end

-- ---- the firewall on the adapter ----

local function firewall_mode()
	if setting("firewall", "on") ~= "on" then
		return "off"
	end
	return setting("firewall_allow_only", "off") == "on" and "strict" or "protect"
end

local listening = {}
local last_firewall
local firewall_settle = 0

local function firewall_args()
	local mode = firewall_mode()
	local args = { "--firewall", mode == "off" and "open" or mode }
	local block, allow = {}, {}
	for _, rule in ipairs(porthole.config.rules("firewall_rules")) do
		local list = rule.action == "allow" and allow or block
		if rule.program then
			local want = rule.program:lower()
			for _, l in ipairs(listening) do
				if l.program:lower() == want then
					list[#list + 1] = l.proto .. ":" .. tostring(l.port)
				end
			end
		else
			local spec = (rule.proto == "any" and "" or rule.proto .. ":") .. tostring(rule.lo)
			if rule.hi ~= rule.lo then
				spec = spec .. "-" .. tostring(rule.hi)
			end
			list[#list + 1] = spec
		end
	end
	if #block > 0 then
		args[#args + 1] = "--block"
		args[#args + 1] = table.concat(block, ",")
	end
	if #allow > 0 then
		args[#args + 1] = "--allow"
		args[#args + 1] = table.concat(allow, ",")
	end
	return args
end

local function refresh_firewall()
	if not helper then
		return
	end
	local line = table.concat(firewall_args(), " ")
	if line ~= last_firewall and porthole.sidecar.control(line) then
		last_firewall = line
	end
end

porthole.on_listening(function(list)
	listening = list
	refresh_firewall()
end)

local stop_helper, start_helper, leave

porthole.on_setting_change(function(key, _value)
	if key == "firewall" or key == "firewall_rules" or key == "firewall_allow_only" then
		firewall_settle = 3
	end
end)

-- ---- the network library ----

local refresh_action

local function run_native(args, on_exit, extra)
	extra = extra or {}
	local ok, handle = pcall(porthole.run_helper, {
		native = "porthole_lan",
		args = args,
		elevate = extra.elevate ~= false,
		tip = extra.tip,
		alternative = extra.alternative,
		on_output = extra.on_output or function(line)
			porthole.log(line)
		end,
		on_exit = on_exit,
	})
	if not ok then
		local reason = tostring(handle):match("^[^\n]*"):gsub("^runtime error: ", "")
		porthole.notify("error", t("native_failed", { error = reason }))
		return nil
	end
	return handle
end

-- ---- the LAN service ----

local service
local user
-- Where the service's files go on a Linux that has no system folder for them.
local user_dir
local install_action, remove_action
local installing
local removing = false

local function note()
	local count = 0
	for _ in addrs do
		count += 1
	end
	porthole.snapshot(
		string.format(
			"role %s, joined %s, adapter up %s, helper %s, host switch %s, heard the host %s\n"
				.. "service %s (%s), %d addresses given, own address %s, subnet %s\n"
				.. "restarting %s, %d retries left, firewall %s",
			tostring(porthole.role()),
			tostring(joined),
			tostring(lan_up),
			helper and "running" or "none",
			tostring(host_on),
			tostring(heard),
			tostring(service),
			removing and "removing" or installing and "installing" or "idle",
			count,
			tostring(my_ip()),
			subnet(),
			tostring(restarting),
			retries_left,
			firewall_mode()
		)
	)
end

local function show_service_state()
	note()
	if not install_action then
		return
	end
	porthole.ui.update_setting_action(install_action, {
		enabled = not installing and not removing and (service == "missing" or service == "outdated"),
		status = service and t("service_state_" .. service) or "",
	})
	porthole.ui.update_setting_action(remove_action, { enabled = not installing and not removing and (service == "ready" or service == "outdated") })
end

local function ask_library(args, pattern, done)
	local answer
	local handle = run_native(args, function(_, note)
		done(answer, note)
	end, {
		elevate = false,
		on_output = function(line)
			answer = answer or line:match(pattern)
		end,
	})
	if not handle then
		done(nil)
	end
end

local checking = {}

local function refresh_service(after)
	checking[#checking + 1] = after or false
	if #checking > 1 then
		return
	end
	ask_library({ "--service-state" }, "^service (%a+)", function(state, note)
		-- Cut short by a session ending, which says nothing about the service: asked again.
		if not state and note == "ended" then
			local waiting = checking
			checking = {}
			for _, f in ipairs(waiting) do
				refresh_service(f)
			end
			return
		end
		service = state or "unsupported"
		local waiting = checking
		checking = {}
		show_service_state()
		render_tab()
		for _, f in ipairs(waiting) do
			if f then
				f()
			end
		end
	end)
end

local function use_service()
	local mode = setting("admin", "service")
	return mode == "service" or (mode == "auto" and OS == "windows")
end

local function install_service(after)
	after = after or function() end
	if service == "unsupported" then
		porthole.notify("info", t("service_unsupported"))
		return after(false)
	end
	if removing then
		return after(false)
	end
	if installing then
		table.insert(installing, after)
		return
	end
	local waiting = { after }
	installing = waiting
	local function finish(ok)
		if installing ~= waiting then
			return
		end
		installing = nil
		show_service_state()
		render_tab()
		for _, callback in ipairs(waiting) do
			callback(ok)
		end
	end
	show_service_state()
	render_tab()
	local function install()
		if installing ~= waiting then
			return
		end
		local args = { "--install-service", "--user", user }
		if user_dir then
			args[#args + 1] = "--dir"
			args[#args + 1] = user_dir
		end
		local handle = run_native(args, function(code, note)
			if note == "denied" or note == "ended" then
				return finish(false)
			end
			refresh_service(function()
				local ok = service == "ready"
				if not ok then
					porthole.log(("service install for user %s ended with code %s (%s), state %s"):format(user, tostring(code), tostring(note), tostring(service)))
				end
				porthole.notify(ok and "info" or "error", t(ok and "service_installed" or "service_install_failed"))
				finish(ok)
			end)
		end, { tip = t("install_tip") })
		if not handle then
			finish(false)
		end
	end
	if user then
		return install()
	end
	ask_library({ "--whoami" }, "^user (%S+)", function(found)
		user = found
		if user then
			ask_library({ "--whoami" }, "^data (.+)$", function(dir)
				user_dir = dir
				install()
			end)
		else
			porthole.log("service install: the library did not say which user this is")
			porthole.notify("error", t("service_install_failed"))
			finish(false)
		end
	end)
end

local function remove_service()
	if removing or installing or (service ~= "ready" and service ~= "outdated") then
		return
	end
	removing = true
	show_service_state()
	render_tab()
	local function finish(ok)
		if ok and use_service() then
			porthole.config.set("admin", "ask")
			if joined then
				leave()
			end
		end
		removing = false
		show_service_state()
		render_tab()
	end
	local handle = run_native({ "--remove-service" }, function(_, note)
		if note == "denied" or note == "ended" then
			return finish(false)
		end
		refresh_service(function()
			local ok = service == "missing"
			finish(ok)
			porthole.notify(ok and "info" or "error", t(ok and "service_removed" or "service_remove_failed"))
		end)
	end)
	if not handle then
		finish(false)
	end
end

local function choose_service(after)
	porthole.config.set("admin", "service")
	if service == "ready" then
		render_tab()
		return after and after(true)
	end
	install_service(after)
end

install_action = porthole.ui.add_setting_action({
	label = t("action_install_service"),
	label_key = "action_install_service",
	description = t("action_install_service_hint"),
	description_key = "action_install_service_hint",
	on_press = function()
		install_service()
	end,
})
remove_action = porthole.ui.add_setting_action({
	label = t("action_remove_service"),
	label_key = "action_remove_service",
	description = t("action_remove_service_hint"),
	description_key = "action_remove_service_hint",
	on_press = remove_service,
})
stop_helper = function()
	lan_up = false
	porthole.sidecar.close()
	if helper then
		helper:stop()
		helper = nil
	end
end

start_helper = function()
	local ip = my_ip()
	-- A refresh, install or elevation card can answer after the user left.
	if not joined or helper or restarting or removing or shared_ip or porthole.sidecar.connected() or not ip then
		return
	end
	generation += 1
	local mine = generation
	local args = { "--sidecar", porthole.sidecar.file(), "--addr", ip .. "/" .. NETMASK_BITS, "--mtu", setting("mtu", "1064") }
	if setting("lan_discovery", "on") == "on" then
		args[#args + 1] = "--discovery"
	end
	if OS == "windows" and setting("private_network", "off") == "on" then
		args[#args + 1] = "--private-network"
	end
	if OS == "windows" and setting("catch_announcements", "on") == "on" then
		args[#args + 1] = "--catch-announcements"
	end
	if OS == "windows" and setting("turn_off_filters", "on") == "on" then
		args[#args + 1] = "--turn-off-filters"
	end
	local firewall = firewall_args()
	last_firewall = table.concat(firewall, " ")
	for _, a in ipairs(firewall) do
		args[#args + 1] = a
	end
	-- A Mac has only a tun, so it joins at the IP level.
	local mode = setting("mode", "auto")
	if mode == "l3" or (mode ~= "l2" and OS == "macos") then
		if OS == "windows" then
			porthole.log("mode l3 is not available on Windows; using the Ethernet adapter")
		else
			args[#args + 1] = "--l3"
		end
	end
	local function on_output(line)
		porthole.log(line)
		-- The helper's last line is the failure reason shown.
		local said = line:match("^porthole%-lan: (.+)$")
		if said then
			last_said = said
		end
		local holder = line:match("already on this LAN through %S+ %(([%d%.]+)%)")
		if holder and not shared_ip then
			shared_ip = holder
		end
	end
	local function on_exit(code, note)
		if mine ~= generation then
			return
		end
		helper = nil
		-- Ended with the session by Porthole itself: nothing failed and nothing is retried.
		if note == "ended" or removing or porthole.sidecar.connected() then
			return refresh_action()
		end
		if restarting then
			restarting = false
			return start_helper()
		end
		if code ~= 0 and code ~= EXIT_SHARED and note ~= "manual" and note ~= "denied" then
			porthole.log("helper ran: " .. table.concat(args, " "))
		end
		if code ~= EXIT_SHARED then
			shared_ip = nil
		end
		if note == "alternative" then
			choose_service(function(ok)
				if ok then
					start_helper()
				else
					joined = false
					refresh_action()
				end
			end)
			return
		elseif note == "denied" then
			joined = false
			porthole.notify("info", t("declined"))
		elseif code == EXIT_SHARED then
			shared_ip = shared_ip or "?"
		elseif joined and note ~= "manual" and code == EXIT_SERVICE_BUSY then
			joined = false
			porthole.notify("warn", t("service_busy"))
		elseif joined and note ~= "manual" then
			if code == EXIT_SERVICE_STALE or code == EXIT_SERVICE_SILENT then
				service = nil
			end
			if retries_left > 0 then
				retries_left -= 1
				retry_in = RETRY_TICKS
				porthole.log("helper exited with " .. tostring(code) .. "; retrying")
			else
				joined = false
				if last_said then
					porthole.notify("error", t("helper_stopped_reason", { reason = last_said }))
				else
					porthole.notify("error", t("helper_stopped", { code = tostring(code) }))
				end
			end
		end
		refresh_action()
	end
	if use_service() and service == nil then
		if not refreshing then
			refreshing = true
			refresh_service(function()
				refreshing = false
				start_helper()
			end)
		end
		return
	end
	if use_service() and service == "ready" then
		local through = { "--via-service" }
		for _, a in ipairs(args) do
			through[#through + 1] = a
		end
		helper = run_native(through, on_exit, { elevate = false, on_output = on_output })
	elseif use_service() and (service == "missing" or service == "outdated") then
		if not refreshing then
			refreshing = true
			install_service(function(ok)
				refreshing = false
				if ok then
					start_helper()
				else
					joined = false
					refresh_action()
				end
			end)
		end
		return
	else
		local tip = t("service_tip")
		if service == "unsupported" then
			tip = t("service_tip_no_systemd")
		elseif OS == "linux" then
			tip = t("service_tip_systemd")
		end
		local alternative = service ~= "unsupported" and t("tab_service_install") or nil
		helper = run_native(args, on_exit, { tip = tip, alternative = alternative, on_output = on_output })
	end
	if not helper then
		joined = false
		refresh_action()
	end
end

porthole.sidecar.on_state(function(_, reason)
	local up = porthole.sidecar.connected()
	last_said = reason or last_said
	-- A pre-reconnect helper can report down after rejoining; only this session's drop counts.
	local was_up = lan_up
	lan_up = up
	if up ~= was_up then
		porthole.log(up and "sidecar connected" or "sidecar disconnected")
	end
	if up then
		retries_left = RETRIES
	elseif was_up and joined and helper then
		porthole.notify("warn", t("adapter_gone"))
	end
	show_addresses()
end)

-- ---- the tab ----

local function restart_lan()
	if not joined then
		return
	end
	shared_ip = nil
	retries_left = RETRIES
	if porthole.role() == "host" then
		for _, line in ipairs(table_lines()) do
			porthole.net.send(line)
		end
	end
	if not helper then
		return start_helper()
	end
	restarting = true
	restart_wait = RESTART_TICKS
	stop_helper()
end

local RESTART_KEYS = {
	admin = true,
	lan_discovery = true,
	catch_announcements = true,
	private_network = true,
	turn_off_filters = true,
	mode = true,
	mtu = true,
	subnet = true,
}

porthole.on_settings_closed(function(changed, now)
	local restart = false
	for _, key in ipairs(changed) do
		restart = restart or RESTART_KEYS[key] == true
	end
	if not restart or not joined then
		return
	end
	-- The settings window's own button was pressed: that was the answer.
	if now then
		return restart_lan()
	end
	porthole.ui.confirm({
		title = t("apply_title"),
		message = t("apply_message"),
		ok = t("action_restart_lan"),
		cancel = t("action_later"),
		on_result = function(ok)
			if ok then
				restart_lan()
			end
		end,
	})
end)

leave = function()
	joined = false
	lan_up = false
	retry_in = 0
	shared_ip = nil
	stop_helper()
	show_addresses()
	refresh_action()
end

local function join_now()
	joined = true
	retries_left = RETRIES
	me = porthole.steam_id()
	if my_ip() then
		start_helper()
	elseif porthole.role() == "host" then
		host_publish()
	else
		asked = true
		porthole.net.send("hi")
	end
	show_addresses()
end

local function join()
	if warned then
		return join_now()
	end
	local mode = firewall_mode()
	local lines = { t("join_message", { count = tostring(math.max(#porthole.roster() - 1, 0)), mode = t("firewall_mode_" .. mode) }) }
	if porthole.lobby_visibility() == "public" then
		lines[#lines + 1] = t("join_public")
	end
	if mode == "off" then
		lines[#lines + 1] = t("join_unprotected")
	end
	porthole.ui.confirm({
		title = t("join_title"),
		message = table.concat(lines, "\n\n"),
		ok = t("action_join"),
		on_result = function(ok)
			if ok then
				warned = true
				join_now()
			end
		end,
	})
end

local tab = porthole.ui.add_tab({ panel = "sharing", title = t("title"), title_key = "title" })

render_tab = function()
	local role = porthole.role()
	local lan_on = role == "host" and setting("lan", "on") == "on" or role == "peer" and host_on
	if not lan_on then
		porthole.ui.render(tab, nil)
		return
	end
	local tree = {}
	if shared_ip then
		tree[#tree + 1] = { "status", "ok", t("lan_shared") }
	elseif lan_up then
		tree[#tree + 1] = { "status", "ok", t("on_lan") }
	elseif joined then
		tree[#tree + 1] = { "status", "info", t("tab_starting") }
	else
		tree[#tree + 1] = { "status", "info", t("tab_not_joined") }
	end
	tree[#tree + 1] = { "text", t("tab_game_order"), muted = true }
	local controls = { "row" }
	do
		controls[#controls + 1] = {
			"button",
			id = "join",
			label = (joined or lan_up) and t("action_leave") or t("action_join"),
			primary = not (joined or lan_up),
			on_press = function()
				if joined or lan_up then
					leave()
				else
					join()
				end
			end,
		}
	end
	if service == nil and #checking == 0 then
		refresh_service()
	end
	if not installing and not removing and service and service ~= "unsupported" and not (use_service() and service == "ready") then
		controls[#controls + 1] = {
			"button",
			id = "service",
			label = service == "ready" and t("tab_service_use") or t("tab_service_install"),
			on_press = function()
				choose_service()
			end,
		}
	end
	do
		controls[#controls + 1] = {
			"toggle",
			id = "auto_join",
			label = t("tab_auto_join"),
			on = setting("auto_join", "on") == "on",
			on_change = function(on)
				porthole.config.set("auto_join", on and "on" or "off")
				if on and lan_on and not joined then
					warned = true
					join_now()
				end
				render_tab()
			end,
		}
	end
	if #controls > 1 then
		tree[#tree + 1] = controls
	end
	porthole.ui.render(tab, tree)
end

-- While on the LAN, the settings window keeps a restart button in view for changes that need one.
local apply_shown
local function show_apply()
	if joined == apply_shown then
		return
	end
	apply_shown = joined
	if not joined then
		return porthole.ui.set_settings_apply(nil)
	end
	local keys = {}
	for key in pairs(RESTART_KEYS) do
		keys[#keys + 1] = key
	end
	porthole.ui.set_settings_apply({
		label = t("action_restart_lan"),
		label_key = "action_restart_lan",
		warning = t("apply_message"),
		warning_key = "apply_message",
		keys = keys,
	})
end

refresh_action = function()
	render_tab()
	show_apply()
end

-- ---- host and member sync ----

-- In Steam id order, so a lobby gets the same addresses again.
host_publish = function()
	local changed = false
	local members = porthole.roster()
	table.sort(members, function(a, b)
		return a.steam_id < b.steam_id
	end)
	forget_departed(members)
	for _, m in ipairs(members) do
		if assign(m.steam_id) then
			changed = true
		end
	end
	if changed or asked then
		porthole.net.send("lan on")
		for _, line in ipairs(table_lines()) do
			porthole.net.send(line)
		end
	end
	-- The host's own address exists only once the roster names it, often after the switch.
	if joined and not helper and porthole.role() == "host" then
		start_helper()
	end
	show_addresses()
end

local function host_set(on)
	if porthole.role() ~= "host" then
		return
	end
	me = porthole.steam_id()
	if on then
		host_publish()
		if not joined and setting("auto_join", "on") == "on" then
			warned = true
			join_now()
		end
		refresh_action()
	else
		joined = false
		stop_helper()
		addrs = {}
		porthole.net.send("lan off")
		show_addresses()
	end
end

local function host_lan_on()
	local auto = setting("auto_join", "on") == "on"
	if host_on then
		return
	end
	host_on = true
	flip_hold = FLIP_HOLD
	-- Back on before the member heard it went off: nothing to tell.
	if not auto and not off_notice_due then
		porthole.notify("info", t("host_turned_on"))
	end
	off_notice_due = false
	if not joined and auto then
		warned = true
		join_now()
	end
	refresh_action()
end

local function sent_by_host(from)
	for _, m in ipairs(porthole.roster()) do
		if m.steam_id == from then
			return m.is_host
		end
	end
	return false
end

porthole.net.on_message(function(from, data)
	local role = porthole.role()
	if role == "host" then
		if data == "hi" then
			if setting("lan", "on") == "on" then
				asked = true
				host_publish()
				asked = false
			else
				porthole.net.send_to(from, "lan off")
			end
		end
		return
	end
	-- Other members' messages pass through the host too; only the host turns the LAN on or off.
	if not sent_by_host(from) then
		return
	end
	heard = true
	if data == "lan on" then
		if host_on or flip_hold == 0 then
			host_lan_on()
		else
			on_due = true
		end
	elseif data == "lan off" then
		on_due = false
		if host_on then
			host_on = false
			if flip_hold == 0 then
				porthole.notify("info", t("host_turned_off"))
			else
				off_notice_due = true
			end
			flip_hold = FLIP_HOLD
		end
		addrs = {}
		leave()
	elseif data:sub(1, 5) == "addr " then
		local net = data:match("net=(%d+%.%d+%.%d+)")
		if net and not private_net(net) then
			net = nil
		end
		local moved = net ~= nil and lan_subnet ~= nil and net ~= lan_subnet
		lan_subnet = net or lan_subnet
		for id, octet in data:gmatch("(%d+):(%d+)") do
			local n = tonumber(octet)
			if n and n >= 1 and n <= 254 then
				addrs[id] = n
			end
		end
		asked = false
		show_addresses()
		if joined and moved then
			restart_lan()
		elseif joined then
			start_helper()
		end
	end
end)

porthole.on_roster_change(function()
	if porthole.role() == "host" then
		if setting("lan", "on") == "on" then
			host_publish()
		end
	else
		show_addresses()
	end
end)

local function stop_all()
	joined = false
	restarting = false
	lan_up = false
	retry_in = 0
	shared_ip = nil
	lan_subnet = nil
	host_on = false
	flip_hold = 0
	on_due = false
	off_notice_due = false
	asked = false
	warned = false
	addrs = {}
	stop_helper()
end

local note_ticks = 0

porthole.on_tick(function()
	note_ticks += 1
	if note_ticks % 10 == 0 then
		note()
	end
	if restarting then
		restart_wait -= 1
		if restart_wait <= 0 then
			restarting = false
			start_helper()
		end
	end
	if flip_hold > 0 then
		flip_hold -= 1
		if flip_hold == 0 and on_due then
			on_due = false
			host_lan_on()
		elseif flip_hold == 0 and off_notice_due then
			off_notice_due = false
			porthole.notify("info", t("host_turned_off"))
		end
	end
	if retry_in > 0 then
		retry_in -= 1
		if retry_in == 0 and joined and not helper then
			start_helper()
		end
	end
	if joined and porthole.role() == "peer" and asked and not my_ip() then
		porthole.net.send("hi")
	end
	if porthole.role() == "peer" and not heard and greetings < 3 then
		greet_ticks += 1
		if greet_ticks % 6 == 0 then
			greetings += 1
			porthole.net.send("hi")
		end
	end
	if firewall_settle > 0 then
		firewall_settle -= 1
		if firewall_settle == 0 then
			refresh_firewall()
		end
	end
end)

porthole.on_role_change(function(role)
	stop_all()
	me = porthole.steam_id()
	if role == "host" then
		if setting("lan", "on") == "on" then
			host_set(true)
		end
	elseif role == "peer" then
		porthole.net.send("hi")
	end
	heard, greetings, greet_ticks = false, 0, 0
	refresh_action()
end)

porthole.ui.add_lobby_setting({
	key = "lan",
	label = t("lobby_label"),
	label_key = "lobby_label",
	description = t("lobby_description"),
	description_key = "lobby_description",
	on_change = host_set,
})

-- Windows keeps its adapter between sessions.
if OS == "windows" then
	local function adapter_tool(flag, done_key)
		run_native({ flag, "--name", "porthole0" }, function(code, note)
			if note == "denied" then
				return
			end
			if code == 0 or note == "manual" then
				porthole.notify("info", t(done_key))
			else
				porthole.notify("error", t("adapter_tool_failed"))
			end
		end)
	end
	porthole.ui.add_setting_action({
		label = t("action_install_adapter"),
		label_key = "action_install_adapter",
		description = t("action_install_adapter_hint"),
		description_key = "action_install_adapter_hint",
		on_press = function()
			adapter_tool("--install-adapter", "adapter_installed")
		end,
	})
	porthole.ui.add_setting_action({
		label = t("action_remove_adapter"),
		label_key = "action_remove_adapter",
		description = t("action_remove_adapter_hint"),
		description_key = "action_remove_adapter_hint",
		on_press = function()
			adapter_tool("--remove-adapter", "adapter_removed")
		end,
	})
end

porthole.on_session_end(function()
	stop_all()
	installing = nil
	removing = false
	refreshing = false
	show_service_state()
end)

show_service_state()
refresh_service()
