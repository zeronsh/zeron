local zeron = require("./zeron")("ssh-fleet")

local Settings = require("@ds/settings")
local Dialog = require("@ds/dialog").Dialog
local Button = require("@ds/button")
local Badge = require("@ds/badge").Badge
local TextField = require("@ds/text_field")
local EmptyState = require("@ds/empty_state")

-- SSH Fleet: saved SSH hosts with tags, a page to manage them,
-- and tools (ssh_list_hosts, ssh_run) so agents can use them.

local store = zeron.store("hosts", {})
local discovered = zeron.store("discovered", {})

local function hosts_now(): { any }
	return store:peek() or {}
end

local function find_host(name: string): any
	for _, h in hosts_now() do
		if h.name == name then
			return h
		end
	end
	return nil
end

local function has_tag(h: any, tag: string): boolean
	for _, t in (h.tags or {}) :: { string } do
		if t == tag then
			return true
		end
	end
	return false
end

local function host_address(h: any): string
	if h.host and h.host ~= "" then
		return if h.user and h.user ~= "" then `{h.user}@{h.host}` else h.host
	end
	return h.address or ""
end

local function ssh_args(h: any, command: string): { string }
	local args = {
		"-o", "BatchMode=yes",
		"-o", "ConnectTimeout=10",
		"-o", "StrictHostKeyChecking=accept-new",
	}
	if h.port then
		table.insert(args, "-p")
		table.insert(args, tostring(h.port))
	end
	table.insert(args, "--")
	table.insert(args, host_address(h))
	table.insert(args, command)
	return args
end

local function parse_tags(text: string): { string }
	local tags = {}
	for tag in string.gmatch(string.lower(text), "[^,%s]+") do
		if not table.find(tags, tag) then
			table.insert(tags, tag)
		end
	end
	return tags
end

local function trim(s: string): string
	return (s:gsub("^%s+", ""):gsub("%s+$", ""))
end

-- Tools for agents ----------------------------------------------------------

zeron.tool { name = "ssh_list_hosts", run = function(_args, _call)
	local out = {}
	for _, h in hosts_now() do
		table.insert(out, {
			name = h.name,
			address = host_address(h),
			user = h.user,
			port = h.port,
			tags = h.tags or {},
			notes = h.notes,
		})
	end
	return { hosts = out, count = #out }
end }

zeron.tool { name = "ssh_run", run = function(args, _call)
	local name = tostring(args.host or "")
	local h = find_host(name)
	if not h then
		error(`no saved host named "{name}" (ssh_list_hosts lists them)`, 0)
	end
	if has_tag(h, "no-agent") then
		error(`host "{name}" is tagged no-agent: agents may not run commands there`, 0)
	end
	local command = args.command
	if type(command) ~= "string" or command == "" then
		error("command must be a non-empty string", 0)
	end
	local timeout = math.clamp(tonumber(args.timeout) or 60, 5, 300)
	local r = zeron.run("ssh", ssh_args(h, command), { timeout = timeout }):await()
	return {
		status = r.status,
		stdout = r.stdout,
		stderr = r.stderr,
		timed_out = r.status == -1,
	}
end }

-- Connecting machines --------------------------------------------------------

local function with_agent_key(fn: (string) -> ())
	zeron.run("ssh-add", { "-L" }, { timeout = 10 }):after(function(r)
		local key: string? = nil
		if r.status == 0 then
			for line in string.gmatch(r.stdout or "", "[^\r\n]+") do
				local l = trim(line)
				if string.match(l, "^ssh%-") or string.match(l, "^ecdsa%-") or string.match(l, "^sk%-") then
					key = l
					break
				end
			end
		end
		if not key then
			zeron.toast("No key in your ssh-agent — run ssh-add on this machine first")
			return
		end
		fn((string.gsub(key, "'", "")))
	end, function(err)
		zeron.toast(`ssh-add: {tostring(err)}`)
	end)
end

-- No $ or double quotes: this also runs inside the double quotes of the
-- key-install command, where the person's own shell would expand them.
local function posix_setup(key: string): string
	local file = "~/.ssh/authorized_keys"
	return `mkdir -p ~/.ssh && chmod 700 ~/.ssh && (tail -c1 {file} 2>/dev/null | grep -q . && echo >> {file}; grep -qxF '{key}' {file} 2>/dev/null || echo '{key}' >> {file}) && chmod 600 {file}`
end

local function copy_setup_posix()
	with_agent_key(function(key)
		ui.clipboard.write(posix_setup(key))
		zeron.toast("Copied — run it on the new machine (Linux, macOS, BSD, WSL)")
	end)
end

-- Wrapped in & { } so a pasted copy runs as one command.
local WINDOWS_SETUP = [=[
& {
$ErrorActionPreference = 'Stop'
$key = '__KEY__'
$me = [Security.Principal.WindowsIdentity]::GetCurrent()
if (-not ([Security.Principal.WindowsPrincipal]$me).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Host 'Open PowerShell with "Run as administrator" and paste this again.' -ForegroundColor Red
    return
}
$login = $me.Name.ToLower()
$local = "$env:COMPUTERNAME\".ToLower()
if ($login.StartsWith($local)) { $login = $login.Substring($local.Length) }
$utf8 = New-Object Text.UTF8Encoding $false
$cfg = "$env:ProgramData\ssh\sshd_config"
$rule = 'ssh-fleet-in'
function Edit-Config([string]$Text, [string]$Login, [bool]$KeysOnly) {
    if ($KeysOnly) {
        $Text = $Text -replace '(?m)^[ \t]*#?[ \t]*PasswordAuthentication[ \t]+\S+[ \t]*(\r?\n|\z)', ''
        $Text = "PasswordAuthentication no`n" + $Text
    }
    $block = "# SSH Fleet: a key for this account only`nMatch User `"$Login`"`n    AuthorizedKeysFile .ssh/authorized_keys __PROGRAMDATA__/ssh/administrators_authorized_keys`n"
    if ($Text.Contains($block)) { return $Text }
    $first = [regex]::Match($Text, '(?m)^[ \t]*Match[ \t]')
    if ($first.Success) { return $Text.Insert($first.Index, "$block`n") }
    $Text.TrimEnd() + "`n`n$block"
}
# A server this script installs takes keys only, from the tailnet and the
# local network. One that was already here keeps its own rules.
if (-not (Get-Service sshd -ErrorAction SilentlyContinue)) {
    Write-Host 'Installing OpenSSH Server (this can take a minute)...'
    if (-not (Get-NetFirewallRule -Name $rule -ErrorAction SilentlyContinue)) {
        New-NetFirewallRule -Name $rule -DisplayName 'OpenSSH Server (SSH Fleet)' -Enabled False -Direction Inbound -Protocol TCP -LocalPort 22 -Action Allow -RemoteAddress '100.64.0.0/10', 'LocalSubnet' | Out-Null
    }
    Get-WindowsCapability -Online -Name 'OpenSSH.Server*' | Select-Object -First 1 | ForEach-Object { Add-WindowsCapability -Online -Name $_.Name | Out-Null }
}
$ours = [bool](Get-NetFirewallRule -Name $rule -ErrorAction SilentlyContinue)
if ($ours) { Get-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -ErrorAction SilentlyContinue | Disable-NetFirewallRule }
if (-not (Test-Path $cfg)) {
    Start-Service sshd
    for ($i = 0; $i -lt 20 -and -not (Test-Path $cfg); $i++) { Start-Sleep -Milliseconds 500 }
}
$dir = "$env:USERPROFILE\.ssh"
$file = "$dir\authorized_keys"
New-Item -ItemType Directory -Force $dir | Out-Null
$have = @()
if (Test-Path $file) { $have = @([IO.File]::ReadAllLines($file) | Where-Object { $_.Trim() -and $_ -cne $key }) }
[IO.File]::WriteAllText($file, (($have + $key) -join "`n") + "`n", $utf8)
icacls $file /inheritance:r /grant '*S-1-5-18:F' /grant '*S-1-5-32-544:F' /grant "*$($me.User.Value):F" | Out-Null
if ($LASTEXITCODE -ne 0) { throw "could not set permissions on $file" }
$old = [IO.File]::ReadAllText($cfg)
$new = Edit-Config $old $login $ours
if ($new -cne $old) {
    [IO.File]::WriteAllText("$cfg.before-ssh-fleet", $old, $utf8)
    [IO.File]::WriteAllText($cfg, $new, $utf8)
    $sshd = (Get-CimInstance Win32_Service -Filter "Name='sshd'").PathName -replace '^"?(.+?\.exe)"?.*$', '$1'
    $ErrorActionPreference = 'Continue'
    $why = & $sshd -t -f $cfg 2>&1 | Out-String
    $bad = $LASTEXITCODE -ne 0
    $ErrorActionPreference = 'Stop'
    if ($bad) {
        [IO.File]::WriteAllText($cfg, $old, $utf8)
        throw "The SSH server rejected the new settings, so the old ones were put back: $why"
    }
}
Set-Service sshd -StartupType Automatic
Restart-Service sshd
if ($ours) { Enable-NetFirewallRule -Name $rule }
Write-Host "Ready. In SSH Fleet, use the username: $login" -ForegroundColor Green
}]=]

local function copy_setup_windows()
	with_agent_key(function(key)
		local cmd = string.gsub(WINDOWS_SETUP, "__KEY__", function()
			return key
		end)
		ui.clipboard.write(cmd)
		zeron.toast("Copied — run it in PowerShell as administrator on the new Windows machine")
	end)
end

local function copy_install_command(h: any)
	with_agent_key(function(key)
		local port = if h.port then ` -p {h.port}` else ""
		local cmd = `ssh{port} {host_address(h)} "{posix_setup(key)}"`
		ui.clipboard.write(cmd)
		zeron.toast(`Copied — paste in a terminal: it asks {h.name}'s password once, then keys take over`)
	end)
end

local function import_ssh_config()
	local text = ui.clipboard.read()
	if type(text) ~= "string" or not string.match(string.lower(text), "host%s") then
		zeron.toast("Copy the contents of your ~/.ssh/config, then press Import")
		return
	end
	local hosts = table.clone(hosts_now())
	local added = 0
	local function known(name: string): boolean
		for _, h in hosts do
			if h.name == name then
				return true
			end
		end
		return false
	end
	-- Saved by alias alone: ssh then applies the whole entry from the config,
	-- its user, port, key and jump host included.
	for line in string.gmatch(text, "[^\r\n]+") do
		local kw, rest = string.match(trim(line), "^(%S+)%s+(.+)$")
		if kw and rest and string.lower(kw) == "host" then
			for alias in string.gmatch(rest, "%S+") do
				local name = string.lower(alias)
				if string.match(alias, "^[%w][%w%.%-_]*$") and not known(name) then
					table.insert(hosts, {
						name = name,
						host = alias,
						tags = { "ssh-config" },
						notes = "",
						added_at = os.time(),
					})
					added += 1
				end
			end
		end
	end
	if added == 0 then
		zeron.toast("No new hosts found in the copied config")
		return
	end
	store:set(hosts)
	zeron.toast(`Imported {added} host{if added == 1 then "" else "s"} from your SSH config`)
end

-- The host dialog (new + edit) ------------------------------------------------

local dlg_open = ui.state("ssh_fleet_dlg_open", false)
local dlg_editing = ui.state("ssh_fleet_dlg_editing", "")
local f_name = ui.state("ssh_fleet_f_name", "")
local f_user = ui.state("ssh_fleet_f_user", "")
local f_host = ui.state("ssh_fleet_f_host", "")
local f_port = ui.state("ssh_fleet_f_port", "")
local f_tags = ui.state("ssh_fleet_f_tags", "")
local f_notes = ui.state("ssh_fleet_f_notes", "")

local function open_host_dialog(h: any?)
	dlg_editing:set(if h and h.saved then h.name else "")
	f_name:set(if h then h.name or "" else "")
	f_user:set(if h then h.user or "" else "")
	f_host:set(if h then h.host or h.address or "" else "")
	f_port:set(if h and h.port then tostring(h.port) else "")
	f_tags:set(if h then table.concat(h.tags or {}, ", ") else "")
	f_notes:set(if h then h.notes or "" else "")
	dlg_open:set(true)
end

local function save_host()
	local n = trim(f_name:peek())
	local hostaddr = trim(f_host:peek())
	local user = trim(f_user:peek())
	if n == "" or hostaddr == "" then
		zeron.toast("A host needs a name and an address")
		return
	end
	local at = string.find(hostaddr, "@", 1, true)
	if at then
		if user == "" then
			user = string.sub(hostaddr, 1, at - 1)
		end
		hostaddr = string.sub(hostaddr, at + 1)
	end
	local prev = dlg_editing:peek()
	if n ~= prev and find_host(n) then
		zeron.toast(`"{n}" is already saved`)
		return
	end
	local p: number? = nil
	if trim(f_port:peek()) ~= "" then
		p = tonumber(trim(f_port:peek()))
		if p == nil or p < 1 or p > 65535 then
			zeron.toast("The port must be a number (1-65535)")
			return
		end
	end
	local rec: any = {
		name = n,
		user = user,
		host = hostaddr,
		port = p,
		tags = parse_tags(f_tags:peek()),
		notes = trim(f_notes:peek()),
		added_at = os.time(),
	}
	local hosts = table.clone(hosts_now())
	if prev ~= "" then
		for i, h in hosts do
			if h.name == prev then
				rec.added_at = h.added_at
				rec.facts = h.facts
				rec.seen_at = h.seen_at
				hosts[i] = rec
			end
		end
	else
		table.insert(hosts, rec)
	end
	store:set(hosts)
	dlg_open:set(false)
	zeron.toast(if prev ~= "" then `Saved {n}` else `Added {n}`)
end

local function host_dialog(): Node
	return Dialog {
		open = dlg_open,
		title = function(): string
			return if dlg_editing:get() ~= "" then `Edit {dlg_editing:get()}` else "New host"
		end,
		size = "md",
		confirm = { label = "Save", keep_open = true, on_click = save_host },
		cancel = "Cancel",
		aside = {
			label = "Copy key-install command",
			keep_open = true,
			on_click = function()
				copy_install_command {
					name = trim(f_name:peek()),
					user = trim(f_user:peek()),
					host = trim(f_host:peek()),
					port = tonumber(trim(f_port:peek())),
				}
			end,
		},
		build = function(): Node
			return ui.column {
				w_full = true,
				gap = "$space.3",
				TextField { value = f_name, label = "Name", placeholder = "buildbox" },
				ui.row {
					w_full = true,
					gap = "$space.3",
					items = "end",
					TextField { value = f_user, label = "Username", placeholder = "root", grow = 1 },
					TextField { value = f_port, label = "Port", placeholder = "22", w = 90, inputmode = "numeric" },
				},
				TextField { value = f_host, label = "Host", placeholder = "192.168.1.40 or box.tailnet.ts.net" },
				TextField { value = f_tags, label = "Tags", placeholder = "build, gpu, read-only, no-agent" },
				TextField { value = f_notes, label = "Notes for agents", placeholder = "Heavy builds only; keep /data untouched" },
			}
		end,
	}
end

local function probe_and_add(user: string)
	local peers = (discovered:peek() or {}) :: { any }
	local tried = 0
	for _, p in peers do
		if p.online and not find_host(p.name) then
			tried += 1
			if tried > 10 then
				break
			end
			local addr = if user ~= "" then `{user}@{p.address}` else p.address
			local args = {
				"-o", "BatchMode=yes",
				"-o", "ConnectTimeout=4",
				"-o", "StrictHostKeyChecking=accept-new",
				"--",
				addr,
				"echo zeron-ok",
			}
			zeron.run("ssh", args, { timeout = 8 }):after(function(r)
				if r.status == 0
					and string.find(r.stdout or "", "zeron-ok", 1, true)
					and not find_host(p.name)
				then
					local hosts = table.clone(hosts_now())
					table.insert(hosts, {
						name = p.name,
						user = user,
						host = p.address,
						tags = { "tailscale", "auto" },
						notes = if p.os ~= "" then p.os else "",
						added_at = os.time(),
						seen_at = os.time(),
					})
					store:set(hosts)
					zeron.toast(`{p.name} accepted your key — added to SSH Fleet`)
				end
			end, function() end)
		end
	end
end

local function scan_tailnet(scanning: any, silent: boolean?, user: string?)
	scanning:set(true)
	zeron.run("tailscale", { "status" }, { timeout = 15 }):after(function(r)
		scanning:set(false)
		if r.status ~= 0 then
			if not silent then
				local why = trim(r.stderr or "")
				zeron.toast(`tailscale: {if why ~= "" then why else `exit {r.status}`}`)
			end
			return
		end
		-- Each line: <100.x ip>  <hostname>  <owner>  <os>  <state...>
		local peers = {}
		for line in string.gmatch(r.stdout or "", "[^\r\n]+") do
			local ip, host, _owner, os_name, rest = string.match(line, "^(%S+)%s+(%S+)%s+(%S+)%s+(%S+)%s*(.*)$")
			if ip and host and (string.find(ip, ".", 1, true) or string.find(ip, ":", 1, true)) and string.match(ip, "^[%x%.:]+$") then
				table.insert(peers, {
					name = string.lower(host),
					address = ip,
					os = string.lower(os_name or ""),
					online = not string.find(rest or "", "offline", 1, true),
				})
			end
		end
		table.sort(peers, function(a, b)
			if a.online ~= b.online then
				return a.online
			end
			return a.name < b.name
		end)
		discovered:set(peers)
		probe_and_add(user or "")
		if not silent then
			zeron.toast(if #peers == 0 then "No peers on your tailnet" else `Found {#peers} machine{if #peers == 1 then "" else "s"}`)
		end
	end, function(err)
		scanning:set(false)
		if not silent then
			zeron.toast(`tailscale: {tostring(err)}`)
		end
	end)
end

local function save_facts(name: string, facts: string)
	local hosts = table.clone(hosts_now())
	for i, h in hosts do
		if h.name == name then
			local hh = table.clone(h)
			hh.facts = facts
			hh.seen_at = os.time()
			hosts[i] = hh
		end
	end
	store:set(hosts)
end

local function ago(t: number?): string
	if not t then
		return ""
	end
	local d = os.time() - t
	if d < 90 then
		return "just now"
	elseif d < 5400 then
		return `{math.floor(d / 60 + 0.5)} min ago`
	elseif d < 129600 then
		return `{math.floor(d / 3600 + 0.5)} h ago`
	end
	return `{math.floor(d / 86400 + 0.5)} days ago`
end

local function discovered_digest(): string
	local parts = {}
	for _, h in (store:get() or {}) :: { any } do
		table.insert(parts, h.name)
	end
	for _, p in (discovered:get() or {}) :: { any } do
		table.insert(parts, `{p.name}|{p.address}|{tostring(p.online)}`)
	end
	return table.concat(parts, "\n")
end

local function peer_row(p: any, user: any): Node
	local saved = find_host(p.name) ~= nil
	return Settings.Row {
		label = p.name,
		description = p.address .. (if p.os ~= "" then ` — {p.os}` else ""),
		badge = Badge {
			if p.online then "online" else "offline",
			size = "sm",
			tone = if p.online then "success" else "neutral",
		},
		control = if saved
			then Badge { "added", size = "sm", tone = "accent" }
			else Button {
				"Add",
				tone = "accent",
				size = "sm",
				on_click = function()
					open_host_dialog {
						name = p.name,
						user = trim(user:peek()),
						host = p.address,
						tags = { "tailscale" },
						notes = if p.os ~= "" then p.os else "",
					}
				end,
			},
	}
end

local function peers_panel(user: any): Node
	return ui.presence(discovered_digest, function(_key: string): Node
		local peers = (discovered:peek() or {}) :: { any }
		if #peers == 0 then
			return ui.column {
				w_full = true,
				p = "$space.4",
				ui.text {
					"Press Scan to find the machines on your tailnet.",
					literal = true,
					text_size = "$font.size.sm",
					color = "$text.tertiary",
					wrap = true,
				},
			}
		end
		local rows = {}
		for _, p in peers do
			table.insert(rows, peer_row(p, user))
		end
		return ui.column { w_full = true, table.unpack(rows) }
	end)
end

-- The page -------------------------------------------------------------------

local function host_digest(): string
	local parts = {}
	for _, h in (store:get() or {}) :: { any } do
		table.insert(parts, `{h.name}|{host_address(h)}|{h.port or ""}|{table.concat(h.tags or {}, ",")}|{h.notes or ""}|{h.facts or ""}|{h.seen_at or ""}`)
	end
	return table.concat(parts, "\n")
end

local function tag_badges(h: any): Node?
	local items = {}
	for _, t in (h.tags or {}) :: { string } do
		table.insert(items, Badge {
			t,
			size = "sm",
			tone = if t == "no-agent" then "danger"
				elseif t == "read-only" or t == "prod" then "warning"
				else "accent",
		})
	end
	if #items == 0 then
		return nil
	end
	return ui.row { gap = "$space.1", items = "center", table.unpack(items) }
end

local function host_row(h: any): Node
	local testing = ui.use_state(false)
	local description = host_address(h)
		.. (if h.port then `:{h.port}` else "")
		.. (if h.notes and h.notes ~= "" then ` — {h.notes}` else "")
	return Settings.Row {
		label = h.name,
		description = description,
		byline = if h.facts and h.facts ~= ""
			then `{h.facts} — checked {ago(h.seen_at)}`
			else nil,
		icon = "remote-server",
		badge = tag_badges(h),
		control = ui.row {
			gap = "$space.2",
			items = "center",
			Button {
				"Test",
				tone = "secondary",
				size = "sm",
				busy = function(): boolean
					return testing:get()
				end,
				on_click = function()
					testing:set(true)
					local probe = "echo zeron-ok; uname -s -m 2>/dev/null; uptime 2>/dev/null | sed 's/^ *//'"
					zeron.run("ssh", ssh_args(h, probe), { timeout = 25 }):after(function(r)
						testing:set(false)
						if r.status == 0 and string.find(r.stdout or "", "zeron-ok", 1, true) then
							local lines = {}
							for line in string.gmatch(r.stdout or "", "[^\r\n]+") do
								local l = trim(line)
								if l ~= "" and l ~= "zeron-ok" then
									if #l > 90 then
										l = string.sub(l, 1, 90) .. "…"
									end
									table.insert(lines, l)
								end
							end
							save_facts(h.name, table.concat(lines, " · "))
							zeron.toast(`{h.name}: connected`)
						else
							local why = trim(r.stderr or "")
							if string.find(why, "Permission denied", 1, true) then
								zeron.toast(`{h.name}: no key access — run the setup command on it first`)
							else
								zeron.toast(`{h.name}: failed ({if why ~= "" then why else `exit {r.status}`})`)
							end
						end
					end, function(err)
						testing:set(false)
						zeron.toast(`{h.name}: {tostring(err)}`)
					end)
				end,
			},
			Button {
				"Edit",
				tone = "secondary",
				size = "sm",
				on_click = function()
					local hh = table.clone(h)
					hh.saved = true
					open_host_dialog(hh)
				end,
			},
			Button {
				"Remove",
				tone = "danger",
				size = "sm",
				on_click = function()
					local kept = {}
					for _, other in hosts_now() do
						if other.name ~= h.name then
							table.insert(kept, other)
						end
					end
					store:set(kept)
					zeron.toast(`Removed {h.name}`)
				end,
			},
		},
	}
end

local function hosts_panel(): Node
	return ui.presence(host_digest, function(_key: string): Node
		local hosts = hosts_now()
		if #hosts == 0 then
			return EmptyState {
				icon = "remote-server",
				title = "No hosts yet",
				body = "Add one on the right, or scan your tailnet. Agents then reach it with the ssh_run tool, guided by its tags.",
			}
		end
		local rows = {}
		for _, h in hosts do
			table.insert(rows, host_row(h))
		end
		return ui.column { w_full = true, table.unpack(rows) }
	end)
end

-- Dashboard chrome ------------------------------------------------------------

local function card(props: any): Node
	return ui.column {
		w_full = true,
		grow = props.grow,
		h_full = props.h_full,
		rounded = "$radius.xl",
		bg = "$zeron.settings.card",
		border = 1,
		border_color = "$zeron.settings.edge",
		overflow = "hidden",
		ui.row {
			w_full = true,
			px = "$space.4",
			py = "$space.3",
			items = "center",
			gap = "$space.2",
			ui.text {
				props.title,
				literal = true,
				text_size = "$font.size.md",
				weight = "$font.weight.semibold",
				color = "$text.primary",
			},
			ui.row { grow = 1 },
			props.action,
		},
		if props.scroll == false
			then props.body
			else ui.scroll { w_full = true, grow = 1, props.body },
	}
end

local function stat_tile(value: string, label: string): Node
	return ui.column {
		w_full = true,
		p = "$space.4",
		gap = "$space.1",
		rounded = "$radius.xl",
		bg = "$zeron.settings.card",
		border = 1,
		border_color = "$zeron.settings.edge",
		ui.text {
			value,
			literal = true,
			text_size = "$font.size.xl",
			weight = "$font.weight.semibold",
			color = "$text.primary",
		},
		ui.text { label, literal = true, text_size = "$font.size.sm", color = "$text.tertiary" },
	}
end

local function stats(): Node
	return ui.presence(function(): string
		return `{host_digest()}||{discovered_digest()}`
	end, function(_key: string): Node
		local hosts = hosts_now()
		local online = 0
		for _, p in (discovered:peek() or {}) :: { any } do
			if p.online then
				online += 1
			end
		end
		local blocked = 0
		for _, h in hosts do
			if has_tag(h, "no-agent") then
				blocked += 1
			end
		end
		return ui.grid {
			w_full = true,
			cols = 3,
			gap = "$space.4",
			stat_tile(tostring(#hosts), "Saved hosts"),
			stat_tile(tostring(online), "Online on your tailnet"),
			stat_tile(tostring(blocked), "Blocked for agents (no-agent)"),
		}
	end)
end

zeron.page {
	id = "fleet",
	title = "SSH Fleet",
	icon = "remote-server",
	build = function(_page): Node
		local scanning = ui.use_state(false)
		local ssh_user = ui.use_state("")
		scan_tailnet(scanning, true, "")
		return ui.column {
			w_full = true,
			h_full = true,
			p = "$space.5",
			gap = "$space.4",
			ui.row {
				w_full = true,
				items = "center",
				gap = "$space.2",
				ui.column {
					grow = 1,
					gap = "$space.1",
					ui.text {
						"SSH Fleet",
						literal = true,
						heading = 1,
						text_size = "$font.size.xl",
						weight = "$font.weight.semibold",
						color = "$text.primary",
					},
					ui.text {
						"Machines reachable over SSH, beside your Zeron devices. Tags guide agents: no-agent blocks them, read-only asks them to change nothing.",
						literal = true,
						text_size = "$font.size.sm",
						color = "$text.tertiary",
						wrap = true,
					},
				},
				Button { "Import SSH config", tone = "secondary", size = "sm", on_click = import_ssh_config },
				Button { "Setup (Mac/Linux)", tone = "secondary", size = "sm", on_click = copy_setup_posix },
				Button { "Setup (Windows)", tone = "secondary", size = "sm", on_click = copy_setup_windows },
				Button {
					"Scan tailnet",
					tone = "secondary",
					size = "sm",
					busy = function(): boolean
						return scanning:get()
					end,
					on_click = function()
						scan_tailnet(scanning, false, trim(ssh_user:peek()))
					end,
				},
			},
			stats(),
			ui.row {
				w_full = true,
				grow = 1,
				gap = "$space.4",
				card {
					title = "Hosts",
					grow = 3,
					h_full = true,
					action = Button {
						"New host",
						tone = "accent",
						size = "sm",
						on_click = function()
							open_host_dialog(nil)
						end,
					},
					body = hosts_panel(),
				},
				card {
					title = "Tailnet",
					grow = 2,
					h_full = true,
					action = TextField { value = ssh_user, placeholder = "ssh user", w = 110 },
					body = peers_panel(ssh_user),
				},
			},
			host_dialog(),
		}
	end,
}
