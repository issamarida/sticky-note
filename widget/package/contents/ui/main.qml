// A KDE Plasma widget for one sticky note.
//
// QML can't write files, so every read and save runs the `sticky-note` program
// (`sticky-note widget …`, see src/widget.rs). That keeps one crash-safe save for the app and
// the widget: the note is written to a temporary file and renamed over the old one, never
// overwritten in place. Removing the widget leaves the note's file where it is.

import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.plasma.plasmoid
import org.kde.plasma.core as PlasmaCore
import org.kde.plasma.plasma5support as P5Support
import org.kde.kirigami as Kirigami

PlasmoidItem {
    id: root

    // Same look as the app.
    readonly property color noteColor: "#fff39e"
    readonly property color textColor: "#202020"
    // Linux caps one shell argument at 128 KiB, so longer notes are sent in parts.
    readonly property int partSize: 100000

    property string text: ""        // what the note says now
    property string savedText: ""   // what its file says, as the text box shows it
    property string fingerprint: "" // what the file held when last read or written
    property bool loaded: false     // never save before the file was read: that would wipe it
    property bool loadFailed: false
    property bool saving: false
    property string error: ""
    property string notice: ""      // not an error, such as a conflict copy; click to dismiss
    property bool replacing: false  // true while text from the file replaces what's shown
    property int editCount: 0
    signal replacedFromDisk()
    // A function, not a bound property: a binding can still hold its old value inside a
    // change handler that runs before it updates, which once skipped the save after a key.
    function isDirty() {
        return loaded && text !== savedText
    }

    // Every command carries this widget's id and a random token: Plasma merges identical
    // commands, so two widgets must never send the same string.
    readonly property string token: Plasmoid.id + "-" + Math.random().toString(36).slice(2)
    property int commandCount: 0
    property var pending: ({})

    Plasmoid.backgroundHints: PlasmaCore.Types.ShadowBackground
    switchWidth: Kirigami.Units.gridUnit * 5
    switchHeight: Kirigami.Units.gridUnit * 5

    onTextChanged: {
        if (replacing)
            return
        editCount += 1
        if (isDirty())
            saveSoon.restart()
    }
    Component.onCompleted: start()

    function quote(s) {
        return "'" + s.replace(/'/g, "'\\''") + "'"
    }

    // The text box turns these into plain newlines and spaces; doing it first means opening a
    // note never counts as a change, so a note is only rewritten when you edit it.
    function normalize(s) {
        return s.replace(/\r\n/g, "\n").replace(/[\r\u2028\u2029]/g, "\n").replace(/\u00a0/g, " ")
    }

    function run(args, done) {
        commandCount += 1
        // ~/.local/bin is where install.sh puts the program, in case it isn't on Plasma's PATH.
        const source = 'PATH="$PATH:$HOME/.local/bin:$HOME/.cargo/bin" sticky-note widget '
            + args + " #" + token + "-" + commandCount
        pending[source] = done
        exec.connectSource(source)
    }

    function failure(code, stderr, what) {
        if (code === 127)
            return "The sticky-note program isn't installed. Run widget/install.sh from the sticky-note repo."
        return what + ": " + (stderr.trim() || "error " + code)
    }

    function start() {
        if (Plasmoid.configuration.notePath) {
            load()
            return
        }
        run("new", (code, out, err) => {
            if (code !== 0) {
                error = failure(code, err, "Couldn't create the note")
                retry.start()
                return
            }
            Plasmoid.configuration.notePath = out.trim()
            load()
        })
    }

    function load() {
        const editsAtRequest = editCount
        run("read " + quote(Plasmoid.configuration.notePath), (code, out, err) => {
            if (code !== 0) {
                loadFailed = true
                error = failure(code, err, "Couldn't open the note")
                retry.start()
                return
            }
            loadFailed = false
            error = ""
            // Typed since this read was asked for, or unsaved text: keep what's shown. The next
            // save checks the file and keeps any version written elsewhere.
            if (editCount !== editsAtRequest || saving || isDirty()) {
                loaded = true
                return
            }
            const reply = out.trim()
            const space = reply.indexOf(" ")
            const onDisk = normalize(decodeURIComponent(space < 0 ? "" : reply.slice(space + 1)))
            fingerprint = space < 0 ? reply : reply.slice(0, space)
            if (onDisk !== text) {
                replacing = true
                text = onDisk
                savedText = text
                replacing = false
                replacedFromDisk()
            } else {
                savedText = onDisk
            }
            loaded = true
        })
    }

    function save() {
        if (!loaded || saving || !isDirty())
            return
        const snapshot = text
        const parts = []
        try {
            const encoded = encodeURIComponent(snapshot).replace(/'/g, "%27")
            let at = 0
            do {
                let end = Math.min(at + partSize, encoded.length)
                if (end < encoded.length) {
                    // Never cut a %XX escape in two.
                    const escape = encoded.lastIndexOf("%", end - 1)
                    if (escape > end - 3)
                        end = escape
                }
                parts.push(encoded.slice(at, end))
                at = end
            } while (at < encoded.length)
        } catch (e) {
            error = "Not saved: " + e
            retry.start()
            return
        }

        saving = true
        const path = quote(Plasmoid.configuration.notePath)
        const expect = fingerprint || "any"
        const send = n => run("write " + path + " " + expect + " " + n + " " + parts.length + " '" + parts[n] + "'", (code, out, err) => {
            if (code !== 0) {
                saving = false
                error = failure(code, err, "Not saved")
                retry.start()
                return
            }
            if (n + 1 < parts.length) {
                send(n + 1)
                return
            }
            // "saved <fingerprint>" or "conflict <fingerprint> <path of the copy>"
            const reply = out.trim().split(" ")
            fingerprint = reply[1] || ""
            if (reply[0] === "conflict") {
                const copy = reply.slice(2).join(" ")
                Plasmoid.configuration.notePath = copy
                notice = "This note was changed somewhere else, so that version was kept. Yours is now "
                    + copy.slice(copy.lastIndexOf("/") + 1) + "."
            }
            saving = false
            savedText = snapshot
            error = ""
            if (isDirty())
                saveSoon.restart()
        })
        send(0)
    }

    P5Support.DataSource {
        id: exec
        engine: "executable"
        connectedSources: []
        onNewData: (source, data) => {
            disconnectSource(source)
            const done = root.pending[source]
            delete root.pending[source]
            const code = data["exit code"] === undefined ? -1 : data["exit code"]
            if (done)
                done(code, data["stdout"] || "", data["stderr"] || "")
        }
    }

    // Saves 0.3 s after the last key, like the app.
    Timer {
        id: saveSoon
        interval: 300
        onTriggered: root.save()
    }

    // After a failure, tries again every 2 s until it works.
    Timer {
        id: retry
        interval: 2000
        onTriggered: !root.loaded || root.loadFailed ? root.start() : root.save()
    }

    fullRepresentation: Rectangle {
        Layout.preferredWidth: Kirigami.Units.gridUnit * 16
        Layout.preferredHeight: Kirigami.Units.gridUnit * 16
        Layout.minimumWidth: Kirigami.Units.gridUnit * 6
        Layout.minimumHeight: Kirigami.Units.gridUnit * 6
        color: root.noteColor
        radius: Kirigami.Units.cornerRadius

        FontLoader {
            id: inter
            source: Qt.resolvedUrl("../fonts/Inter-Regular.ttf")
        }

        QQC2.ScrollView {
            anchors.fill: parent
            anchors.bottomMargin: errorBar.visible ? errorBar.height : 0
            QQC2.ScrollBar.vertical: NoteScrollBar {
                parent: scroller
                x: scroller.width - width
                y: scroller.topPadding
                height: scroller.availableHeight
            }
            id: scroller
            QQC2.ScrollBar.horizontal.policy: QQC2.ScrollBar.AlwaysOff

            QQC2.TextArea {
                id: area
                text: root.text
                // Until the box is set up, any change is its own clean-up of the text (line
                // endings), not typing, so it must not count as an edit.
                property bool ready: false
                onTextChanged: if (ready) root.text = text
                Component.onCompleted: {
                    if (text !== root.text && !root.isDirty()) {
                        root.replacing = true
                        root.text = text
                        root.savedText = text
                        root.replacing = false
                    }
                    ready = true
                }
                textFormat: TextEdit.PlainText
                wrapMode: TextEdit.Wrap
                readOnly: !root.loaded
                persistentSelection: true
                color: root.textColor
                selectionColor: "#3d7be0"
                selectedTextColor: "#ffffff"
                placeholderText: root.loaded ? "Write something…" : ""
                placeholderTextColor: Qt.rgba(0, 0, 0, 0.4)
                font.family: inter.status === FontLoader.Ready ? inter.font.family : Kirigami.Theme.defaultFont.family
                font.pixelSize: 16
                padding: Kirigami.Units.largeSpacing
                // Room for the scroll bar, which is drawn over the note's right edge.
                rightPadding: Kirigami.Units.largeSpacing + 8
                background: null
                // Keeps the cursor where it was when an edit made elsewhere is loaded.
                property int lastCursor: 0
                onCursorPositionChanged: if (!root.replacing) lastCursor = cursorPosition
                Connections {
                    target: root
                    function onReplacedFromDisk() {
                        area.cursorPosition = Math.min(area.lastCursor, area.length)
                    }
                }
                // Picks up edits made elsewhere (a text editor, a sync tool) when you click back in.
                onActiveFocusChanged: if (activeFocus && root.loaded && !root.isDirty() && !root.saving) root.load()
            }
        }

        Rectangle {
            id: errorBar
            visible: root.error !== "" || root.notice !== ""
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.bottom: parent.bottom
            height: errorLabel.implicitHeight + Kirigami.Units.smallSpacing * 2
            color: root.error !== "" ? "#c62828" : "#5d5a3c"
            radius: Kirigami.Units.cornerRadius

            QQC2.Label {
                id: errorLabel
                anchors.fill: parent
                anchors.margins: Kirigami.Units.smallSpacing
                text: root.error !== "" ? root.error : root.notice
                color: "#ffffff"
                wrapMode: Text.Wrap
                verticalAlignment: Text.AlignVCenter
            }

            MouseArea {
                anchors.fill: parent
                enabled: root.error === ""
                onClicked: root.notice = ""
            }
        }
    }
}
