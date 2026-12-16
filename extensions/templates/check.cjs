;(async () => {
  const { chromium } = require("playwright")
  const assert = require("node:assert/strict")
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM, headless: true })
  try {
    const p = await browser.newPage({ viewport: { width: 1250, height: 800 }, offline: true })
    p.setDefaultTimeout(2200)
    const errors = []
    p.on("pageerror", (e) => errors.push(e.message))
    p.on("console", (m) => {
      if (m.type() === "error") console.log(m.text().slice(0, 170))
    })
    const file = require("node:url").pathToFileURL(
      require("node:path").join(__dirname, "index.html"),
    ).href
    await p.addInitScript(() => {
      window.sent = []
      window.ipc = { postMessage: (s) => window.sent.push(s === "ready" ? s : JSON.parse(s)) }
    })
    const item = {
      id: "demo",
      subject: "Séjour",
      name: "Bienvenue",
      account: null,
      html: "<table width='100%' cellpadding='18'><tr><td style='background-color:#edf6f5'><h2>Bonjour Alex</h2><p>Votre chambre est prête.</p><a style='color:white;padding:10px;background-color:#057b72' href='https://example.org'>Découvrir</a></td></tr></table>",
    }
    const payload = {
      community: [require("./community/atelier.json")],
      templates: [item],
      accounts: [],
      locale: "fr",
      mode: "library",
      favorites: [],
      recipient: { email: "demo@example.invalid", name: "Alex Morgan" },
    }
    const screenshot = (name) =>
      process.argv[2] && p.screenshot({ path: process.argv[2] + "/" + name + ".png" })
    const click = (key) => p.click('[data-do="' + key + '"]')
    const start = async (data) => {
      await p.goto(file)
      assert.deepEqual(await p.evaluate(() => window.sent), ["ready"])
      await p.evaluate((v) => window.receive(v), data)
    }
    const mailbox = {
      ...payload,
      defaultAccount: "reservations",
      accounts: [{ id: "reservations", label: "reservations@example.invalid" }],
    }
    await start({ ...mailbox, mode: "new" })
    assert.equal(await p.inputValue("#account"), "reservations")
    await screenshot("mailbox")
    await p.fill("#name", "Welcome")
    await click("save")
    assert.equal(await p.evaluate(() => window.sent.at(-1).account), "reservations")
    await start({ ...mailbox, mode: "edit", selected: "demo" })
    assert.equal(await p.inputValue("#account"), "")
    await p.fill("#name", "Keep this edit")
    await p.evaluate(() => window.receive({ updatedTemplates: [] }))
    assert.equal(await p.inputValue("#name"), "Keep this edit")
    await start({ ...mailbox, mode: "edit", selected: "demo", templates: [{ ...item, version: "older" }] })
    await p.fill("#name", "Edited")
    await click("save")
    assert.equal(await p.evaluate(() => window.sent.at(-1).version), "older")
    await p.evaluate(() => window.receive({ saved: "copy", version: "new" }))
    assert((await p.locator("#notice").innerText()).includes("copie"))
    await start(mailbox)
    await p.evaluate((m) => window.receive({ updatedTemplates: [{ ...m, name: "Latest" }] }), item)
    assert((await p.locator("#work").innerText()).includes("Latest"))
    await start(payload)
    await click("list2")
    await screenshot("gallery")
    await click("list0")
    await click("edit0")
    const frame = p.frameLocator("#canvas")
    await frame.locator("h2").click()
    await screenshot("studio")
    await frame.locator("h2").evaluate((h) => {
      h.textContent = "Bonjour Lise"
      h.dispatchEvent(new Event("input", { bubbles: true }))
    })
    await click("code")
    assert.equal(await p.inputValue("#source"), item.html.replace("Alex", "Lise"))
    await click("visual")
    await click("add-button")
    await click("preview")
    await click("device")
    await click("save")
    const saved = await p.evaluate(() => window.sent.at(-1))
    assert.equal(saved.action, "save")
    assert(saved.html.includes("Bonjour Lise"))
    assert(saved.html.includes("Découvrir"))
    await p.evaluate(() => window.receive({ saved: "demo" }))
    await click("back")
    await click("list2")
    await click("use0")
    await p.locator("form button").click()
    assert((await p.evaluate(() => window.sent.at(-1).html)).includes("Bonjour Alex"))
    await start({ ...payload, mode: "compose", draft: { subject: "Hello", html: "<p>Text</p>" } })
    await click("apply")
    assert.equal(await p.evaluate(() => window.sent.at(-1).action), "replace")
    await start({ ...payload, locale: "en", mode: "new" })
    await click("code")
    await p.fill(
      "#source",
      '<p>Safe</p><script>window.top.bad=true</script><img src="file:///ignored" onerror="alert(1)">',
    )
    await click("preview")
    assert.equal(await frame.locator("script,[onerror],[src]").count(), 0)

    await click("code")
    assert((await p.inputValue("#source")).includes("<script>"))
    await click("convert")
    await click("code")
    assert(!(await p.inputValue("#source")).includes("<script>"))
    await start({ ...payload, mode: "edit", selected: "demo", templates: [{ ...item, subject: null }] })
    await click("save")
    assert.equal(await p.evaluate(() => window.sent.at(-1).subject), "")
    await start({ ...payload, mode: "new" })
    await p.fill("#name", "Test")
    await p.waitForFunction(() => window.sent.some((v) => v.action === "recover"))
    await start({ ...payload, mode: "edit", selected: "demo" })
    await frame.locator("h2").click()
    await p.keyboard.press("End")
    await p.keyboard.type("!")
    assert((await frame.locator("h2").innerText()).includes("!"))
    await click("code")
    assert((await p.inputValue("#source")).includes("cellpadding="))
    await start({ ...payload, mode: "edit", selected: "demo" })
    await click("add-title")
    await p.evaluate(() => {
      const dt = new DataTransfer()
      const fire = (node, type) =>
        node.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }))
      fire(document.querySelector("#drag-current"), "dragstart")
      fire(document.querySelector("#canvas").contentDocument.querySelector("td"), "drop")
    })
    assert.equal(await frame.locator("body > :first-child").innerText(), "Titre")
    await click("undo")
    assert.equal(await frame.locator("body > table:first-child").count(), 1)
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
})()
