local M = {}

export type Host = {
	id: string,
	name: string,
	address: string,
	hasCertificate: boolean,
	fingerprint: string?,
	status: string,
	error: string?,
	version: string?,
	compatible: boolean?,
	deviceId: string?,
}

export type Now = {
	active: string,
	disconnected: boolean,
	localConnected: boolean,
	hosts: { Host },
}

M.now = ui.shared("hosts", {
	active = "local",
	disconnected = false,
	localConnected = false,
	hosts = {},
} :: Now)

M.list = ui.computed(function(): { Host }
	return M.now:get().hosts or {}
end)

M.active = ui.computed(function(): string
	return M.now:get().active or "local"
end)

M.disconnected = ui.computed(function(): boolean
	return M.now:get().disconnected == true
end)

M.local_connected = ui.computed(function(): boolean
	return M.now:get().localConnected == true
end)

function M.active_host(): Host?
	local id = M.active:get()
	if id == "local" then
		return nil
	end
	for _, h in M.list:get() do
		if h.id == id then
			return h
		end
	end
	return nil
end

function M.save(req: {
	id: string?,
	name: string,
	address: string,
	token: string?,
	tlsCertPem: string?,
	tlsFingerprint: string?,
	clearCertificate: boolean?,
}): any
	return ui.call("hosts.save", req)
end

function M.delete(id: string): any
	return ui.call("hosts.delete", id)
end

function M.inspect_cert(address: string): any
	return ui.call("hosts.inspect_cert", address)
end

function M.test(req: {
	id: string?,
	address: string?,
	token: string?,
	tlsCertPem: string?,
	tlsFingerprint: string?,
	clearCertificate: boolean?,
}): any
	return ui.call("hosts.test", req)
end

function M.connect(id: string)
	ui.call("hosts.connect", id)
end

function M.reconnect(id: string)
	ui.call("hosts.reconnect", id)
end

function M.disconnect()
	ui.call("hosts.disconnect", nil)
end

function M.switch_local()
	ui.call("hosts.switch_local", nil)
end

return M
