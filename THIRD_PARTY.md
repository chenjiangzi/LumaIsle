# 光屿修图第三方组件说明

以下出处与许可适用于各自的作品。仓库没有附带个人照片、账号凭据或第三方应用的安装文件。发行包中的第三方许可与通知位于 `licenses` 和 `runtime`，模型的来源、固定版本及 SHA-256 见 [tools/models.json](tools/models.json)。

## 文件操作

- [same-file 1.0.6](https://crates.io/crates/same-file/1.0.6) 用于核对导出路径是否指向原片。此处选用 [MIT 许可](crates/lumacore/licenses/same-file-MIT.txt)。文件内容摘要使用 RustCrypto 的 sha2，相关许可见便携包中的 `licenses/Rust-components.txt`。

## 图像算法与数据

- [PhotoCraft](https://github.com/storytold/photocraft/tree/f58d30c04719237d61e2cfd0c93938de957e1221/crates/algo/src) 的魔棒和选区边缘处理、去饱和、液化、焦带、重照明及镜头光晕算法使用 MIT 许可。改编代码中保留了出处，作者与许可全文见 [PhotoCraft-MIT.txt](crates/lumacore/licenses/PhotoCraft-MIT.txt)。
- [Photoshop-Retouch-Skill](https://github.com/Nan20000515/Photoshop-Retouch-Skill) 的 MIT 许可流程用于光线复查的同位置亮度点、过曝检查和肤质参考与调色参考分工。原项目依赖 macOS Photoshop，光屿只采用了可移植的测光与复查思想，没有复制 Swift 自动化或 Photoshop 控制代码。许可全文见 [Photoshop-Retouch-Skill-MIT.txt](crates/lumacore/licenses/Photoshop-Retouch-Skill-MIT.txt)。
- [Lensfun](https://github.com/lensfun/lensfun/tree/f6becae1fff2016dd4efeaef9373b4d43b995a4c/data/db) 机身及镜头数据库由 Lensfun contributors 提供。转换为内部格式的畸变记录、系数表及标定数据改编部分沿用 [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/)。见 [原始文件清单](crates/lumacore/licenses/Lensfun-source.txt)及 [20–60 mm 标定](crates/lumacore/licenses/Lensfun-20-60.xml)。未打包 Lensfun 动态库。
- 应用图标、内置样片封面和合成测试图随工程提供。对比页的色卡由 [charts.py](tools/charts.py) 生成。公开人像测试集和私人相册均未随包分发。

## Windows 便携包

| 功能 | 来源及说明 |
| --- | --- |
| 人脸检测 | [YuNet](https://github.com/opencv/opencv_zoo/tree/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_detection_yunet)，MIT，Shiqi Yu |
| 人脸网格 | [Google MediaPipe Face Landmarks](https://huggingface.co/senty-au/face_landmarks_detector-ONNX/tree/337d58218b5b1cc597ca3c67360880b920f6ce7b)，ONNX 转换由 senty-au 提供，Apache-2.0，使用原样文件，更名为 facemesh.onnx |
| 人体检测与姿态 | [OpenCV Zoo](https://github.com/opencv/opencv_zoo/tree/48b10fa505aeb51fbd127fc60a5c660040e823b7/models) 的 person_detection_mediapipe 与 pose_estimation_mediapipe，Apache-2.0 |
| 本机跨图候选 | [OpenCV Zoo SFace](https://github.com/opencv/opencv_zoo/tree/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_recognition_sface)，Yaoyao Zhong、Chengrui Wang，Apache-2.0。候选需要人工核对 |
| 人物抠图 | [MODNet](https://huggingface.co/Xenova/modnet/tree/fa2fa546052fba4c08921230a26cc69a333fca12)，Zhang 等，Apache-2.0 |
| 人像分区 | [Google MediaPipe Selfie Multiclass](https://huggingface.co/senty-au/selfie_multiclass_256x256-ONNX/tree/6db8421a7150ac20558f2c24675078eb3a1a04d0)，Apache-2.0 |
| 场景及宠物分区 | [PP-MobileSeg](https://github.com/PaddlePaddle/PaddleSeg) 末端上采样移到 Rust，Google Coral DeepLabV3 的输入输出增加类型转换。权重未改动。具体来源和修改见发行包内 pp-mobileseg-base.LICENSE.txt 和 deeplab-pets.LICENSE.txt，Apache-2.0 |
| 导出降噪 | [Intel Open Image Denoise](https://github.com/RenderKit/oidn) RT LDR Small，使用 [pmndrs 转换权重](https://github.com/pmndrs/denoiser-weights/tree/24f30f6b04fc6e8c3b1b1993227d230d3a9344f1/models)，发行包附 Intel-OIDN-LICENSE.txt 和 OIDN-LICENSE.txt |
| 相对景深与超分 | [Depth Anything V2 Small](https://huggingface.co/onnx-community/depth-anything-v2-small/tree/4472b7362082ad9968fee890ca0f1e5aca36b93d) 量化版及 [ONNX Model Zoo ESPCN](https://github.com/onnx/models/tree/main/validated/vision/super_resolution/sub_pixel_cnn_2016)，Apache-2.0 |
| 美学与技术质量 | [idealo NIMA MobileNet](https://github.com/idealo/image-quality-assessment/tree/dceaf7c2d218bc6e80b21d6e147e3b56a21b7f31/models/MobileNet)，Apache-2.0。AVA 和 TID2013 两套权重经 [转换脚本](tools/convert_nima.py) 导出为 ONNX，保留分布输出。见 [许可](crates/lumacore/licenses/NIMA-Apache-2.0.txt) |
| 手部保护 | OpenCV Zoo [手掌检测](https://github.com/opencv/opencv_zoo/tree/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/palm_detection_mediapipe)与 [手部关键点](https://github.com/opencv/opencv_zoo/tree/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/handpose_estimation_mediapipe)，[Apache-2.0](crates/lumacore/licenses/OpenCV-hands.txt)。模型沿用上游文件，Rust 改写锚点、定向裁切与坐标变换 |
| 眼镜保护 | Mantas Birškus 的 [Glasses Detector v1.0.0](https://github.com/mantasu/glasses-detector/releases/tag/v1.0.0)，[MIT](crates/lumacore/licenses/Glasses-MIT.txt)。[转换脚本](tools/convert_glasses.py) 适配 TinySegNet 全镜分割网络并导出固定尺寸 ONNX。程序另加双侧置信度判断 |
| 推理运行时 | [Microsoft ONNX Runtime 1.25.1](https://pypi.org/project/onnxruntime/1.25.1/)，Windows x64 CPU 库，MIT。包含原始 LICENSE 与 ThirdPartyNotices.txt |

Windows 构建依赖的版本和许可见发行包内 `licenses/Rust-components.txt`。字体遵循对应字体许可。与程序一起分发的 [rawler 0.8.0](https://crates.io/crates/rawler/0.8.0) 与 [option-ext 0.2.0](https://crates.io/crates/option-ext/0.2.0) 保持上游代码，原始源码包见 `licenses/Library-sources.zip`。对应的应用源码可在本次发布标签下载。如需替换这些库，可以解压对应的 .crate 文件，在工作区 Cargo.toml 的 `[patch.crates-io]` 中指定本地源码路径，执行 `cargo build --release --workspace` 重新链接。

## 可选功能

- 可选的 [SegFormer B0 Clothes 转换模型](https://huggingface.co/Xenova/segformer_b0_clothes/tree/a2489ea8e7ec1ee912190546bad31a4906ccca76) 通过 clothes 组单独安装。[原模型卡](https://huggingface.co/mattmdjaga/segformer_b0_clothes) 标注 MIT，使用前请核对转换文件和数据集条款。公开包不附这份权重。
- [LaMa](https://huggingface.co/Carve/LaMa-ONNX/tree/c3c0c9e468934d62e79c329e35d82dd09ff8c444) 用于涂抹消除，Apache-2.0。见发行目录的 LaMa-LICENSE.txt。
- [GFPGAN](https://github.com/TencentARC/GFPGAN) 及其 [ONNX 文件](https://huggingface.co/facefusion/models-3.0.0/tree/728b9659bd9691bf32cbf7f61af478d94b7ba81e) 用于面部修复。许可及例外见 GFPGAN-LICENSE.txt，请在单独下载前核对上游使用条件。
- 本地填充与扩图可以单独下载 [stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp/releases/tag/master-1243-999f489) Windows CPU 组件、SD 1.5 Inpainting Q8_0 与 [LCM-LoRA](https://huggingface.co/latent-consistency/lcm-lora-sdv1-5/tree/cf2fced511dbe7e26c8d1d397e728fbab875db4b)。先查看 OpenRAIL-M.txt、lcm-license.txt 和相应模型页面的用途限制。
- 浏览器配合、外部模型网关和服务的使用受相应服务条款与账户额度约束。光屿与这些服务提供商没有隶属关系。

## 相机显影与色彩管理

显影复用 [Rawler 0.8.0](https://github.com/dnglab/dnglab/tree/main/rawler) 的相机数据、黑白电平归一化、去马赛克、矩阵与白点转换。读写配置使用 [kamadak-exif](https://github.com/kamadak/exif-rs) 和 [moxcms](https://github.com/awxkee/moxcms)。Bayer 降噪、按相邻像素重建高光、三通道 DCP 校准、HSV 表插值和组照测量由光屿实现。验证用的 [RawTherapee 相机配置](https://github.com/RawTherapee/RawTherapee/tree/ed85e6628fdc7a7ef305cb8c32c7075f70111abf/rtdata/dcpprofiles) 未随本软件分发。用户按需选择自己持有的配置文件。

## 内置经典 LUT

- 7 套富士机内拟色参考[厂商对风格的文字说明](https://www.fujifilm-x.com/en-us/products/film-simulation/)，由光屿[独立计算](tools/film_looks.py)，采用[项目许可](LICENSE)。没有复制相机厂商的配置文件，也未将 abpy 的社区色表纳入光屿程序、源码或 55 套独立下载包。
- 7 套电影效果以 Jan Lohse 的 [Spectral Film LUT](https://github.com/JanLohse/spectral_film_lut/tree/dd6b3ff2131c3c52ffabcc72196d71d73e717a2c) 模拟负片和拷贝片。光屿按已显影的 sRGB 照片调整白点和影调，适用[该组件的 MIT 许可](crates/lumacore/licenses/Spectral-Film-LUT-MIT.txt)。
- 5 套来自 [GlassMeter film looks](https://github.com/TrondW/glassmeter-film-looks/tree/6a65ee016120d6fc3e17219c8a7d7a1d187abd90)，保留 33³ 网格，转为每通道 16 位。Film simulations from GlassMeter by Glass Works (glass-works.ai). [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)，[许可全文](crates/lumacore/licenses/GlassMeter-CC-BY-4.0.txt)。分享时请保留署名、许可与修改说明。
- 39 个反转片、负片和黑白模拟来自 João Almeida 的 [t3mujinpack](https://github.com/t3mujin/t3mujinpack/tree/0b421f3e25209ed78253d1724a29cc6255c5e7fe/haldcluts)，采用 [MIT 许可](crates/lumacore/licenses/t3mujinpack-MIT.txt)。光屿将 sRGB Hald CLUT 重采样为 49 × 49 × 49 色表。
- 6 个创意和明暗变换来自 Tanishq Pal 的 [OpenLUTs](https://github.com/darkyboys/openluts/tree/b30533c4d292a66e0733b69981bde709cc3fda68) 和 [GTG Color Grading](https://github.com/darkyboys/gtg-color-grading/tree/62fe12d95099b6ce4b0e495e80a13b3f85e23017)。上游采用 [CC0 1.0](crates/lumacore/licenses/OpenLUTs-CC0.txt)。光屿保留 64 × 64 × 64 原网格。
- 所有内置色表以每通道 16 位小端整数编码，保留原表通道顺序。每个 ID 的来源、原文件或生成脚本摘要、许可和转制摘要见[源码目录清单](https://github.com/chenjiangzi/LumaIsle/blob/v1.17.0/crates/lumacore/assets/luts/catalog.json)，便携包另有 docs/classic-luts.json。产品名称用于说明模拟对象，未获胶片厂商认证。
- 祛雾在 Rust 中独立实现，参考 He、Sun、Tang 的[暗通道先验](https://people.csail.mit.edu/kaiming/cvpr09/index.html)和[导向滤波](https://people.csail.mit.edu/kaiming/eccv10/index.html)原理。[O-HAZE](https://data.vision.ee.ethz.ch/cvl/ntire18/o-haze/) 仅用于本机评测。发行包不含评测集照片。

## 摄影工具与选装模型

- 光屿 1.15 使用 [CPython Windows embeddable](https://www.python.org/downloads/windows/)、[OpenCV](https://github.com/opencv/opencv)、[NumPy](https://github.com/numpy/numpy) 和 [Pillow](https://github.com/python-pillow/Pillow) 的公开二进制文件。版本、来源、文件大小与 SHA-256 固定在 [运行时清单](tools/lab-runtime.json)。相应通知保存在便携包的 `lab/LICENSE.txt`、`lab/cv2` 和 `lab/*.dist-info`。SQLite 用于本地目录，Little CMS 用于打样。
- [xml-rs](https://github.com/netvl/xml-rs) 解析 XMP，[Chrono](https://github.com/chronotope/chrono) 进行拍摄时间运算。参考 [Adobe XMP 规范](https://developer.adobe.com/xmp/docs/)、[LightCraft 目录映射](https://github.com/storytold/lightcraft/blob/d3c346be05d374ff5a0dc8dc5492ad90442251d2/crates/engine/src/lightroom_catalog.rs) 与 [LUMIX Remote 接口](https://github.com/sapoepsilon/lumix-remote/blob/985977636202bdeff5acaea82444c914834b1e1f/server/app.py)。未捆绑其他修图程序、相机服务器或 Adobe 配置。
- [选装模型安装器](tools/install_photo_models.py)从 [darktable-ai](https://github.com/darktable-org/darktable-ai/releases/tag/release-5.6.0) 提取指定权重。模型、包和文件分别核对摘要，分发版不含这两个权重。[RawNIND](https://github.com/darktable-org/darktable-ai/blob/26df71e4969bde11464eca52828a77d249e5bbe0/models/rawdenoise-nind/model.yaml) 由 Benoit Brummer 提供，上游标注 GPL-3.0。[RealPLKSR](https://github.com/darktable-org/darktable-ai/blob/26df71e4969bde11464eca52828a77d249e5bbe0/models/upscale-realplksr/model.yaml) 由 Dongheon Lee 等提出，上游标注 MIT。模型仍按各自的许可使用，不改用光屿源码许可。
