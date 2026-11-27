# Conduit 资产与视觉基线

真实资产：`assets/conduit.png`，复制自仓库 `assets/app-icons/128x128.png`；三版均 base64 内嵌同一 PNG，无描摹或改色。已查看实图：深墨色圆角方形、白色断口 C、青绿横线。无需装饰摄影，产品内容是工作空间、会话、运行轨迹与消息。

已有远控基线（来自实际 app.css）：canvas #0e0e10，sidebar #131315，surface #19191c，raised #202024，hover #242428，border #2b2b30，input #3a3b42，text #f3f3f4，muted #a1a1a8，subtle #7d7d85，primary #3b82f6，primary-hover #4b8df7，on-primary #fff，success #4ade80，warning #e3b96b，warning-border #4a3b22，warning-bg #1d1a14，danger #e6a1a1，danger-border #5c332c，danger-bg #2a1d1a，focus #8297b5；control-radius 8px，card-radius 12px；body 15px/1.5，message 14px/1.65，label 12px，padding 8/12/14/16/20px；motion 100/140ms，ease cubic-bezier(.22,1,.36,1)。

探索 token（不是正式品牌规范）：

|用途|目录优先|运行优先|聊天优先|
|---|---|---|---|
|背景|#f4f6f5|#101416|#f7f8fa|
|内容面|#ffffff|#191f22|#ffffff|
|正文|#182825|#f2f5f4|#19252f|
|辅助正文|#566661|#a9b7b2|#596975|
|主动作|#116b58|#70e1bf（深字）|#235f9d|
|语义|绿运行/琥珀等待/灰完成|同左|同左|
|形式|工作空间分栏目录|暗色分段运行清单|浅蓝空间带与白色对话画布|

字体：Segoe UI / Microsoft YaHei / PingFang SC / system-ui；代码与运行时长用 Consolas / monospace。无外部字体请求。原型正文 16px、信息行 14–16px、标签 12px、标题 24–30px。触控控件最低 44px。图标使用原生线条几何表示导航，不用 emoji、厂商伪 logo 或装饰插画。
