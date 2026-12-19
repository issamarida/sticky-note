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
    property string savedText: ""   // what its file says
    property bool loaded: false     // never save before the file was read: that would wipe it
    property bool saving: false
    property string error: ""
    property bool replacing: false  // true while text from the file replaces what's shown
    signal replacedFromDisk()
    readonly property bool dirty: loaded && text !== savedText

    property int commandCount: 0
    property var pending: ({})

    Plasmoid.backgroundHints: PlasmaCore.Types.ShadowBackground
    switchWidth: Kirigami.Units.gridUnit * 5
    switchHeight: Kirigami.Units.gridUnit * 5

    onTextChanged: if (dirty) saveSoon.restart()
    Component.onCompleted: start()

    function quote(s) {
        return "'" + s.replace(/'/g, "'\\''") + "'"
    }

    function run(args, done) {
        commandCount += 1
        // The trailing comment makes each command unique, so two equal saves are never merged.
        const source = "sticky-note widget " + args + " #" + commandCount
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
        run("read " + quote(Plasmoid.configuration.notePath), (code, out, err) => {
            if (code !== 0) {
                error = failure(code, err, "Couldn't open the note")
                retry.start()
                return
            }
            const onDisk = decodeURIComponent(out.trim())
            // Take the file's text only when nothing typed here is waiting to be saved.
            if (!dirty && onDisk !== text) {
                replacing = true
                savedText = onDisk
                text = onDisk
                replacing = false
                replacedFromDisk()
            } else if (!dirty) {
                savedText = onDisk
            }
            loaded = true
            error = ""
        })
    }

    function save() {
        if (!loaded || saving || !dirty)
            return
        saving = true
        const snapshot = text
        const encoded = encodeURIComponent(snapshot).replace(/'/g, "%27")
        const parts = []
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

        const path = quote(Plasmoid.configuration.notePath)
        const send = n => run("write " + path + " " + n + " " + parts.length + " '" + parts[n] + "'", (code, out, err) => {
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
            saving = false
            savedText = snapshot
            error = ""
            if (dirty)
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
        onTriggered: root.loaded ? root.save() : root.start()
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
            QQC2.ScrollBar.horizontal.policy: QQC2.ScrollBar.AlwaysOff
            id: scroller

            QQC2.TextArea {
                id: area
                text: root.text
                onTextChanged: root.text = text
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
                // Picks up edits made elsewhere (the app, a text editor) when you click back in.
                // Keeps the cursor where it was when an edit made elsewhere is loaded.
                property int lastCursor: 0
                onCursorPositionChanged: if (!root.replacing) lastCursor = cursorPosition
                Connections {
                    target: root
                    function onReplacedFromDisk() {
                        area.cursorPosition = Math.min(area.lastCursor, area.length)
                    }
                }
                onActiveFocusChanged: if (activeFocus && root.loaded && !root.dirty && !root.saving) root.load()
            }
        }

        Rectangle {
            id: errorBar
            visible: root.error !== ""
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.bottom: parent.bottom
            height: errorLabel.implicitHeight + Kirigami.Units.smallSpacing * 2
            color: "#c62828"
            radius: Kirigami.Units.cornerRadius

            QQC2.Label {
                id: errorLabel
                anchors.fill: parent
                anchors.margins: Kirigami.Units.smallSpacing
                text: root.error
                color: "#ffffff"
                wrapMode: Text.Wrap
                verticalAlignment: Text.AlignVCenter
            }
        }
    }
}
