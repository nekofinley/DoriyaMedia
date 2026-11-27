import { platform } from './platform/index.js'

const webPlayerComponent = () => import('./views/Player.vue')
const nativePlayerComponent = () => import('./views/NativePlayer.vue')

export function createRoutes(loginComponent) {
  const playerComponent = platform.capabilities.nativePlayer === true
    ? nativePlayerComponent
    : webPlayerComponent

  return [
    { path: '/login', component: loginComponent, meta: { public: true, chrome: false } },
    // The links in outgoing mail land here. Public and bare: someone following a
    // reset link has no session, and does not need the site chrome around a form.
    { path: '/verify-email', component: () => import('./views/VerifyEmail.vue'), meta: { public: true, chrome: false, title: '验证邮箱' } },
    { path: '/reset-password', component: () => import('./views/ResetPassword.vue'), meta: { public: true, chrome: false, title: '重设密码' } },
    // Device approval belongs to the browser session, not the native WebView.
    { path: '/device', component: () => import('./views/DeviceAuthorize.vue'), meta: { chrome: false, title: '设备授权', requiredCapability: 'webFeatures' } },
    { path: '/', component: () => import('./views/Home.vue'), meta: { title: '首页', overlay: true } },
    { path: '/bangumi', component: () => import('./views/Bangumi.vue'), meta: { title: '追番', requiredCapability: 'webFeatures' } },
    { path: '/requests', component: () => import('./views/Requests.vue'), meta: { title: '求片', requiredCapability: 'webFeatures' } },
    { path: '/requests/manage', component: () => import('./views/RequestManage.vue'), meta: { title: '求片管理', admin: true, requiredCapability: 'adminSettings' } },
    { path: '/library/:id', component: () => import('./views/Library.vue'), meta: { title: '媒体库', overlay: true } },
    { path: '/item/:id', component: () => import('./views/Detail.vue'), meta: { title: '详情', overlay: true } },
    { path: '/season/:id', component: () => import('./views/Season.vue'), meta: { title: '剧集', overlay: true } },
    // A catalogue hit being imported: its own live loading page, then the show.
    { path: '/import/:sourceId/:seasonId', component: () => import('./views/Import.vue'), meta: { title: '入库', requiredCapability: 'webFeatures' } },
    { path: '/browse/:id?', component: () => import('./views/Browse.vue'), meta: { title: '文件', requiredCapability: 'webFeatures' } },
    { path: '/play/:fileId', component: playerComponent, meta: { fullscreen: true, title: '播放', requiredCapability: ['webPlayer', 'nativePlayer'] } },
    // The settings backend is the admin's alone and remains Web-only in W1.
    { path: '/settings', component: () => import('./views/Settings.vue'), meta: { title: '设置', admin: true, requiredCapability: 'adminSettings' } },
    { path: '/:pathMatch(.*)*', redirect: '/' },
  ]
}
