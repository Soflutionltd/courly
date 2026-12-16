-- description: Restore a single junk message through the action worker
-- ceiling: 60s

local client, err = harness.spawn(harness.data_dir("wanted_sender"))
harness.assert(err == nil, "spawn failed")
local ready = client:request("BootReady")
harness.assert(ready.ready, "service not ready")
local queue = client:notifications()
local account = client:request("TestSeedAccount", {
    email = "owner@example.test", provider = "harness-offline",
})
local thread = client:request("TestSeedThread", {
    account_id = account.account_id, thread_id = "junk", label_ids = { "SPAM" },
})
local function restore(address, expected)
    local ack = client:request("ActionExecutePlan", {operations = {{
        account_id = account.account_id, thread_id = thread.thread_id,
        message_id = thread.message_id, operation = "RestoreSender", address = address,
    }}})
    harness.assert(ack.journaled, "missing action")
    local deadline = harness.now_ms() + 10000
    while harness.now_ms() < deadline do
        local event = queue:recv(1)
        if event and event.type == "ActionCompleted" and event.plan_id == ack.plan_id then
            local read = client:request("TestThreadRead", {
                account_id = account.account_id, thread_id = thread.thread_id,
            })
            harness.assert_eq(#read.label_ids, 1, "unexpected folders")
            harness.assert_eq(read.label_ids[1], expected, "wrong folder")
            return
        end
    end
    harness.assert(false, "action timed out")
end
restore("wrong@example.test", "SPAM")
restore("sender@example.test", "INBOX")
harness.sleep(300)
local pending = client:request("TestPendingOpsRead", {
    account_id = account.account_id, resource_id = thread.thread_id, operation_type = "spam",
})
harness.assert_eq(pending.pending, 1, "offline move lost before remote delivery")
harness.assert(client:shutdown(), "shutdown failed")
