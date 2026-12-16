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
      if (m.type() === "error") errors.push(m.text().slice(0, 200))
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
      community: [require("../community/atelier.json")],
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
    await start({
      ...mailbox,
      mode: "edit",
      selected: "demo",
      templates: [{ ...item, version: "older" }],
    })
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
    await start({
      ...payload,
      mode: "edit",
      selected: "demo",
      templates: [{ ...item, subject: null }],
    })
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
        node.dispatchEvent(
          new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }),
        )
      fire(document.querySelector("#drag-current"), "dragstart")
      fire(document.querySelector("#canvas").contentDocument.querySelector("td"), "drop")
    })
    assert.equal(await frame.locator("body > :first-child").innerText(), "Titre")
    await click("undo")
    assert.equal(await frame.locator("body > table:first-child").count(), 1)
    await p.setViewportSize({ width: 1500, height: 960 })
    await start({ ...mailbox, templates: [] })
    await screenshot("library-azur")
    assert.equal(await p.locator(".card").count(), 8)
    await click("edit0")
    await frame
      .locator("img")
      .first()
      .evaluate((img) => img.decode())
    await screenshot("studio-azur")
    assert.equal(await p.locator("#canvas").evaluate((node) => node.clientWidth), 640)
    await click("clone")
    assert.equal(await frame.locator("body > p").count(), 2)
    await click("remove")
    assert.equal(await frame.locator("body > p").count(), 1)
    await click("add-layout2")
    assert.equal(await frame.locator("table:last-child td").count(), 3)
    await click("tool2")
    await click("add-photo3")
    await click("save")
    const newsletter = await p.evaluate(() => window.sent.at(-1))
    assert.equal(newsletter.action, "save")
    assert.equal(newsletter.account, "reservations")
    assert.equal(newsletter.id, null)
    assert(newsletter.html.includes("data:image/webp"))
    assert(newsletter.html.includes('class="courly-newsletter"'))
    assert(!newsletter.html.includes("contenteditable"))
    assert(Buffer.byteLength(newsletter.html) < 2097152)
    await p.evaluate(() => window.receive({ saved: "example", version: "rev" }))
    await click("apply")
    await p.locator("form button").click()
    assert.equal(await p.evaluate(() => window.sent.at(-1).action), "insert")
    await start({ ...payload, locale: "en", templates: [] })
    await click("edit0")
    await frame
      .locator("img")
      .first()
      .evaluate((img) => img.decode())
    await screenshot("studio-preview")
    await start({ ...payload, locale: "en", templates: [] })
    await click("newText")
    await p.fill("#name", "Message")
    await p.fill("#source", "Hello <team>\nSecond line")
    await click("save")
    assert.equal(
      await p.evaluate(() => window.sent.at(-1).html),
      "<p>Hello &lt;team&gt;<br>Second line</p>",
    )
    await start({ ...payload, locale: "en", templates: [] })
    await click("newCode")
    await p.fill("#source", "<h2>News</h2>")
    await click("visual")
    assert.equal(await frame.locator("h2").innerText(), "News")
    await click("device")
    assert.equal(await p.locator("#canvas").evaluate((node) => node.clientWidth), 375)
    await p.setViewportSize({ width: 990, height: 720 })
    await p.waitForTimeout(100)
    assert(await p.locator("#top").evaluate((node) => node.scrollWidth <= node.clientWidth))
    await start({
      ...payload,
      templates: [{ ...item, subject: "{{prenom}}", html: "<p>Hello {{first_name}}</p>" }],
    })
    await click("use0")
    assert.equal(await p.locator("form input").count(), 1)
    await p.locator("form button").click()
    const personalized = await p.evaluate(() => window.sent.at(-1))
    assert.equal(personalized.subject, "Alex")
    assert.equal(personalized.html, "<p>Hello Alex</p>")
    await start({
      ...payload,
      mode: "edit",
      selected: "demo",
      templates: [{ ...item, html: "<p>First</p>" }],
    })
    const updateText = (label) =>
      frame.locator("p").evaluate((paragraph, value) => {
        paragraph.textContent = value
        paragraph.dispatchEvent(new Event("input", { bubbles: true }))
      }, label)
    await updateText("Changed")
    await click("export")
    assert.equal(await p.evaluate(() => window.sent.at(-1).html), "<p>Changed</p>")
    await updateText("First")
    await click("save")
    assert.equal(await p.evaluate(() => window.sent.at(-1).html), "<p>First</p>")
    await start({
      ...payload,
      mode: "edit",
      selected: "demo",
      templates: [{ ...item, html: "<h1>Title</h1><div>First</div><div>Second</div><p>Text</p>" }],
    })
    await click("text")
    await click("plain")
    assert.equal(await p.inputValue("#source"), "Title\nFirst\nSecond\nText")
    await p.setViewportSize({ width: 1500, height: 960 })
    await start({ ...mailbox, templates: [], locale: "en" })
    await click("newRich")
    await p.fill("#name", "Welcome")
    const editableBody = frame.locator("body")
    await editableBody.click()
    await p.keyboard.type("Hello everyone")
    const selectWord = () => editableBody.evaluate(el => {
      const current = el.ownerDocument
      const walker = current.createTreeWalker(el, NodeFilter.SHOW_TEXT)
      const word = walker.nextNode()
      current.getSelection().setBaseAndExtent(word, 0, word, 5)
    })
    await selectWord()
    await click("bold")
    await click("italic")
    await p.selectOption("#family", "Georgia")
    await p.fill("#points", "26")
    await p.locator("#points").press("Tab")
    const computedWord = () => editableBody.evaluate(el => {
      const walker = el.ownerDocument.createTreeWalker(el, NodeFilter.SHOW_TEXT)
      const info = []
      while (walker.nextNode()) {
        const word = walker.currentNode
        const style = getComputedStyle(word.parentElement)
        info.push([word.nodeValue, style.fontWeight, style.fontStyle, style.fontFamily, style.fontSize])
      }
      return info
    })
    const richRuns = await computedWord()
    assert.equal(richRuns[0][0], "Hello")
    assert.equal(richRuns[0][1], "700")
    assert.equal(richRuns[0][2], "italic")
    assert.match(richRuns[0][3], /Georgia/)
    assert.equal(richRuns[0][4], "26px")
    assert.equal(richRuns.at(-1)[1], "400")
    await selectWord()
    await click("link")
    await p.fill("#linkForm input", "https://example.test/hello")
    await p.click("#linkForm button[type=submit]")
    await click("visual")
    assert.equal(await frame.locator("a").innerText(), "Hello")
    await click("save")
    const formatted = await p.evaluate(() => window.sent.at(-1))
    assert(formatted.html.includes("26px"))
    assert(formatted.html.includes("https://example.test/hello"))
    await start({ ...mailbox, templates: [] })
    await click("edit0")
    const hero = frame.locator("img").first()
    await p.locator("#canvas").evaluate(canvas => canvas.contentDocument.querySelector("img").decode())
    const size = () => p.locator("#canvas").evaluate(canvas => {
      const img = canvas.contentDocument.querySelector("img")
      return [img.offsetWidth, img.offsetHeight]
    })
    const original = await size()
    assert.equal(original[0], 640)
    await hero.click()
    assert.equal(await p.locator(".resizePoint").count(), 8)
    await screenshot("image-edit")
    const drag = async (direction, dx, dy) => {
      const handle = p.locator('[data-edge="' + direction + '"]')
      const box = await handle.boundingBox()
      const startX = box.x + box.width / 2, startY = box.y + box.height / 2
      await p.mouse.move(startX, startY)
      await p.mouse.down()
      await p.mouse.move(startX + dx, startY + dy, { steps: 6 })
      await p.mouse.up()
    }
    await drag("se", -120, -40)
    const shrunk = await size()
    assert(shrunk[0] < original[0] - 50)
    assert(Math.abs(shrunk[0] / shrunk[1] - original[0] / original[1]) < 0.04)
    await drag("s", 0, 35)
    assert((await size())[1] > shrunk[1] + 15)
    await p.click(".photoTools [data-do=fullImage]")
    assert.deepEqual(await size(), original)
    await p.fill('[data-field="imageLink"]', "https://example.test/cover")
    await p.fill('[data-field="alt"]', "Coastal view")
    await click("device")
    await p.locator("#canvas").evaluate(canvas => canvas.contentDocument.querySelector("img").decode())
    assert.equal((await size())[0], 375)
    await hero.click()
    const files = p.waitForEvent("filechooser")
    await p.click(".photoTools [data-do=replaceImage]")
    await (await files).setFiles({
      name: "test.png",
      mimeType: "image/png",
      buffer: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIW2P4//8/AwAI/AL+KDvXAAAAAElFTkSuQmCC", "base64"),
    })
    await frame.locator('a img[src^="data:image/png"]').waitFor()
    await click("device")
    await frame.locator("h1").click()
    await drag("e", -100, 0)
    assert(await frame.locator("h1").evaluate(el => el.offsetWidth < 610))
    await click("export")
    const modified = await p.evaluate(() => window.sent.at(-1).html)
    assert(modified.includes('alt="Coastal view"'))
    assert(modified.includes("https://example.test/cover"))
    assert(!/resizePoint|photoTools|contenteditable|id="highlight"/.test(modified))
    const sentActions = () => p.evaluate(() => window.sent.map(message => message.action))
    await start({ ...mailbox, templates: [] })
    await click("edit0")
    await click("mail")
    const exitDialog = p.locator("#exitDialog")
    assert(await exitDialog.isVisible())
    assert.deepEqual(await exitDialog.locator("button").allTextContents(), ["Ne pas enregistrer", "Annuler", "Enregistrer"])
    await screenshot("exit-mail")
    await p.keyboard.press("Escape")
    assert(!(await exitDialog.isVisible()))
    await click("mail")
    await click("cancelExit")
    assert(!(await sentActions()).includes("close"))
    await click("mail")
    await click("saveExit")
    assert((await sentActions()).includes("save"))
    assert(!(await sentActions()).includes("close"))
    await p.evaluate(() => window.receive({ error: true }))
    assert(await p.locator("#name").isEditable())
    assert(!(await sentActions()).includes("close"))
    await click("mail")
    await click("saveExit")
    await p.evaluate(() => window.receive({ saved: "photo" }))
    assert.deepEqual((await sentActions()).slice(-2), ["clear", "close"])
    await start({ ...mailbox, mode: "edit", selected: "demo" })
    await click("mail")
    assert.equal((await sentActions()).at(-1), "close")
    await start({ ...mailbox, mode: "edit", selected: "demo" })
    await p.fill("#name", "Edited")
    await click("back")
    await click("discard")
    assert(await p.locator("#library").isVisible())
    assert(!(await sentActions()).includes("save"))
    assert(!(await sentActions()).includes("close"))
    await click("back")
    assert.equal((await sentActions()).at(-1), "close")
    await start({ ...mailbox, locale: "en", mode: "new" })
    await click("code")
    await p.fill("#source", "<p>Message</p>")
    await click("back")
    await click("saveExit")
    assert(await exitDialog.isVisible())
    await p.fill("#exitName", "Our news")
    await p.keyboard.press("Enter")
    assert.equal(await p.evaluate(() => window.sent.find(m => m.action === "save").name), "Our news")
    await p.evaluate(() => window.receive({ saved: "named" }))
    assert(await p.locator("#library").isVisible())
    assert(!(await sentActions()).includes("close"))
    await start({ ...payload, mode: "compose", draft: { subject: "Hello", html: "<p>Text</p>" } })
    await p.fill("#subject", "Edited")
    await click("mail")
    await click("saveExit")
    assert.equal((await sentActions()).at(-1), "replace")
    await start({ ...mailbox, mode: "edit", selected: "demo" })
    await p.fill("#subject", "Discard")
    await click("mail")
    await click("discard")
    assert.deepEqual((await sentActions()).slice(-2), ["clear", "close"])
    assert(!(await sentActions()).includes("save"))
    assert.deepEqual(errors, [])
  } finally {
    await browser.close()
  }
})()
