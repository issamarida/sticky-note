// A thin scroll bar drawn over the note, in the note's own colours. It shows while you scroll
// or point at it, fades out shortly after, and stays hidden when everything fits. It doesn't use
// the desktop style's bar, whose track and arrows look out of place on a coloured note.

import QtQuick
import QtQuick.Controls.Basic as Basic

Basic.ScrollBar {
    id: bar

    padding: 3
    minimumSize: 0.08
    policy: size < 1 ? Basic.ScrollBar.AsNeeded : Basic.ScrollBar.AlwaysOff
    background: null

    contentItem: Rectangle {
        implicitWidth: bar.hovered || bar.pressed ? 8 : 5
        implicitHeight: implicitWidth
        radius: width / 2
        color: Qt.rgba(0, 0, 0, bar.pressed ? 0.5 : bar.hovered ? 0.38 : 0.26)
        opacity: 0

        Behavior on implicitWidth {
            NumberAnimation { duration: 120 }
        }

        states: State {
            name: "shown"
            when: bar.active && bar.size < 1
            PropertyChanges {
                bar.contentItem.opacity: 1
            }
        }

        transitions: Transition {
            from: "shown"
            SequentialAnimation {
                PauseAnimation { duration: 700 }
                NumberAnimation {
                    property: "opacity"
                    to: 0
                    duration: 250
                }
            }
        }
    }
}
