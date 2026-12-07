// Raye Community on the desktop: the chat page in its own window, with its
// own saved sign-in. Loaded by the desktop launcher.
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Window
import QtCore
import QtWebEngine
import "navigation.js" as Nav

ApplicationWindow {
    id: win
    width: 1100
    height: 720
    minimumWidth: 420
    minimumHeight: 360
    visible: !Qt.application.arguments.includes("--background") || !desktop.hasTray()
    title: "Raye Community"
    color: "#111114"

    readonly property string home: Nav.setting(Qt.application.arguments, "url", "https://community.rayelinux.com")
    readonly property string account: Nav.setting(Qt.application.arguments, "account", "https://account.rayelinux.com")
    readonly property var allowed: [home, account]
    property bool failed: false
    property var notifications: ({})
    property var rayeAccount: null
    property bool awaitingDesktopTicket: false

    function deliverDesktopTicket(ticket) {
        if (!win.awaitingDesktopTicket)
            return;
        win.awaitingDesktopTicket = false;
        const js = "window.__rayeDesktopTicket && window.__rayeDesktopTicket(" + JSON.stringify(ticket || "") + ");";
        view.runJavaScript(js);
    }

    function initRayeAccountBridge() {
        try {
            const bridge = Qt.createQmlObject(
                'import QtQuick\n' +
                'import org.raye.account\n' +
                'QtObject {\n' +
                '  readonly property bool signedIn: RayeAccount.signedIn\n' +
                '  signal ticketReady(string ticket)\n' +
                '  function request(state) { RayeAccount.requestCommunityTicket(state); }\n' +
                '  property var conn: Connections {\n' +
                '    target: RayeAccount\n' +
                '    function onCommunityTicketReady(t) { ticketReady(t); }\n' +
                '  }\n' +
                '}',
                win,
                "rayeAccountBridge"
            );
            bridge.ticketReady.connect(function(ticket) {
                win.deliverDesktopTicket(ticket);
            });
            win.rayeAccount = bridge;
        } catch (e) {
            win.rayeAccount = null;
        }
    }

    function reveal() {
        showNormal();
        raise();
        requestActivate();
    }

    // Leave any voice call cleanly (topology hand-over) before quitting.
    function quitApp() {
        quitFallback.start();
        view.runJavaScript("window.rayeVoiceLeave && window.rayeVoiceLeave(); true", function () { Qt.quit(); });
    }

    Timer {
        id: quitFallback
        interval: 1500
        onTriggered: Qt.quit()
    }

    // With a tray the window only hides: a call keeps running, as in Discord.
    onClosing: function (event) {
        if (desktop.hasTray()) {
            event.accepted = false;
            hide();
        } else {
            event.accepted = false;
            quitApp();
        }
    }

    Connections {
        target: desktop
        function onShowWindow() { win.reveal(); }
        function onNotificationClicked(id) {
            const notification = win.notifications[id];
            if (!notification)
                return;
            win.reveal();
            notification.click();
        }
        function onNotificationClosed(id) {
            const notification = win.notifications[id];
            if (notification) {
                delete win.notifications[id];
                notification.close();
            }
        }
    }
    readonly property bool fr: Qt.locale().name.substring(0, 2) === "fr"

    // Disk-based only once it has a name: switched here, before the first
    // page, so the sign-in is saved and survives a restart.
    Component.onCompleted: {
        profile.offTheRecord = false;
        if (profile.httpUserAgent.indexOf("RayeCommunityDesktop") === -1)
            profile.httpUserAgent = profile.httpUserAgent + " RayeCommunityDesktop";
        win.initRayeAccountBridge();
        const notifications = profile.queryPermission(win.home, WebEnginePermission.Notifications);
        if (notifications.state === WebEnginePermission.Ask)
            notifications.grant();
        view.url = win.home + "/cinny/";
    }

    Shortcut {
        sequence: StandardKey.Quit
        onActivated: win.quitApp()
    }

    Shortcut {
        sequence: "Ctrl+W"
        onActivated: win.close()
    }

    // Its own saved sign-in, apart from any browser.
    WebEngineProfile {
        id: profile
        storageName: "raye-community"
        persistentCookiesPolicy: WebEngineProfile.ForcePersistentCookies
        // Attachments are saved like any download, then shown in the file manager.
        downloadPath: StandardPaths.writableLocation(StandardPaths.DownloadLocation).toString().replace("file://", "")
        onDownloadRequested: function (download) {
            download.accept();
        }
        onDownloadFinished: function (download) {
            if (download.state === WebEngineDownloadRequest.DownloadCompleted)
                Qt.openUrlExternally("file://" + download.downloadDirectory);
        }
        httpCacheType: WebEngineProfile.DiskHttpCache

        onPresentNotification: function (notification) {
            if (Nav.origin(notification.origin) !== Nav.origin(win.home)) {
                notification.close();
                return;
            }
            const id = desktop.notify(notification.title, notification.message);
            if (!id) {
                notification.close();
                return;
            }
            win.notifications[id] = notification;
            notification.closed.connect(function () {
                if (win.notifications[id]) {
                    delete win.notifications[id];
                    desktop.closeNotification(id);
                }
            });
            notification.show();
        }
    }

    WebEngineView {
        id: view
        anchors.fill: parent
        profile: profile
        backgroundColor: "#111114"
        settings.javascriptCanOpenWindows: false
        settings.localContentCanAccessRemoteUrls: false
        settings.localContentCanAccessFileUrls: false
        settings.pluginsEnabled: false
        settings.screenCaptureEnabled: true
        settings.playbackRequiresUserGesture: false

        onNavigationRequested: function (request) {
            if (!request.isMainFrame)
                return;
            var urlStr = String(request.url);
            if (urlStr.indexOf("raye-community-auth://ticket?") === 0) {
                request.action = WebEngineNavigationRequest.IgnoreRequest;
                var m = /[?&]state=([A-Za-z0-9_-]{16,128})/.exec(urlStr);
                if (m && win.rayeAccount && win.rayeAccount.signedIn) {
                    win.awaitingDesktopTicket = true;
                    win.rayeAccount.request(decodeURIComponent(m[1]));
                } else {
                    win.awaitingDesktopTicket = true;
                    win.deliverDesktopTicket("");
                }
                return;
            }
            var where = Nav.decide(request.url, win.allowed);
            if (where === "stay")
                return;
            request.action = WebEngineNavigationRequest.IgnoreRequest;
            if (where === "browser")
                Qt.openUrlExternally(request.url);
        }
        onNewWindowRequested: function (request) {
            if (Nav.decide(request.requestedUrl, []) === "browser")
                Qt.openUrlExternally(request.requestedUrl);
        }
        onPermissionRequested: function (permission) {
            if (Nav.origin(permission.origin) === Nav.origin(win.home)
                    && (permission.permissionType === WebEnginePermission.Notifications
                        || permission.permissionType === WebEnginePermission.MediaAudioCapture
                        || permission.permissionType === WebEnginePermission.MediaVideoCapture
                        || permission.permissionType === WebEnginePermission.MediaAudioVideoCapture
                        || permission.permissionType === WebEnginePermission.DesktopVideoCapture
                        || permission.permissionType === WebEnginePermission.DesktopAudioVideoCapture))
                permission.grant();
            else
                permission.deny();
        }
        onLoadingChanged: function (info) {
            if (info.status === WebEngineLoadingInfo.LoadFailedStatus
                    && info.errorDomain !== WebEngineLoadingInfo.NoErrorDomain
                    && !(info.errorDomain === WebEngineLoadingInfo.HttpStatusCodeDomain && info.errorCode >= 400 && info.errorCode < 500))
                win.failed = true;
            else if (info.status === WebEngineLoadingInfo.LoadSucceededStatus)
                win.failed = false;
        }
        onTitleChanged: win.title = title ? title : "Raye Community"
    }

    Rectangle {
        anchors.fill: parent
        visible: win.failed
        color: "#111114"
        ColumnLayout {
            anchors.centerIn: parent
            spacing: 14
            Label {
                Layout.alignment: Qt.AlignHCenter
                text: win.fr ? "Raye Community est injoignable pour le moment." : "Raye Community can't be reached right now."
                color: "#f2f2f5"
                font.pixelSize: 18
            }
            Label {
                Layout.alignment: Qt.AlignHCenter
                text: win.fr ? "Vérifiez votre connexion, puis réessayez." : "Check your connection, then try again."
                color: "#a8a8b3"
            }
            Button {
                Layout.alignment: Qt.AlignHCenter
                text: win.fr ? "Réessayer" : "Try again"
                onClicked: { win.failed = false; view.url = win.home + "/cinny/"; view.reload(); }
            }
        }
    }
}
